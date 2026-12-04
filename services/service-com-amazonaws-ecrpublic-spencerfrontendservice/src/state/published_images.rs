// SPDX-License-Identifier: CC0-1.0

//! The MIRROR of the Docker Official Images the gallery AWS serves publishes itself, and which
//! of its repositories' releases this emulator holds.
//!
//! # What is decided here, and why
//!
//! The gallery AWS serves carries one public registry per publishing account, each under its
//! own alias, and this emulator holds a STORE for exactly one of them — this account's
//! ([`super::gallery_pull`]). A reference into any other alias is therefore a reference into a
//! registry whose repositories no store here lists, which is why nothing is decided against
//! such a fetch: an absent store is not evidence that an image is missing.
//!
//! That is not the whole truth for the registry AWS publishes in the gallery ITSELF. The
//! `docker` alias is the gallery's mirror of the Docker Official Images, and the repository
//! list of that mirror is a PUBLISHED FACT rather than an absent store: the namespace it
//! carries is the Docker Official Images, whose own catalogue IS the list of those repositories
//! ([`OFFICIAL_IMAGE_NAMES`]). So that catalogue decides a reference into the mirror
//! ([`mirrored_release`]):
//!
//! * a name the catalogue LISTS is a repository the gallery holds, and the gallery serves an
//!   anonymous pull of the releases it publishes — so the reference is SERVED, resolved to the
//!   manifest the mirror publishes for that release ([`release_manifest`]);
//! * a name the catalogue does not list names no repository at all, and the registry answers it
//!   as one;
//! * for the few repositories this emulator also holds the RELEASES of ([`PUBLISHED_REPOSITORIES`]),
//!   the tags that entry publishes refine the first case: a tag it publishes names an image and
//!   any other tag names none, exactly as a repository of this registry's own does.
//!
//! Deciding it matters because a compute service of this emulator does not merely pass such a
//! reference along: it FETCHES the image before it starts a container of it, and it reports what
//! that fetch came to — the pull outcome a kubelet records for a pod, the image-fetch reason a
//! task or a job reports — so a reference nothing here decides leaves such a client with no
//! outcome at all, unable to tell a pull it was authorized for from one it was not.
//!
//! Holding a release is about the FETCH, which is the registry's own answer, and not about what
//! a container then does with the image: the program an image declares is stated beside its
//! releases ([`PublishedRepository::image_program`]) for the repositories whose entry is held
//! here, and nothing is stated for the rest — this emulator holds no configuration blob of
//! theirs — so a container of one of those has no program of the image's to run. Whether the
//! compute service that started the container can perform the program it did get is that
//! service's own question, a reading of the RUN rather than of the pull.
//!
//! # What the entries state, and where they come from
//!
//! The published facts themselves live beside this reading ([`published_catalogue`]): the
//! catalogue of repositories that namespace publishes, and one entry per repository this
//! emulator also holds the releases of — the alias it is published under, its repository name
//! and the tags its gallery listing carries (`gallery.ecr.aws/docker/…`, which mirrors the
//! Docker Official Images' own tag lists; the same listing a client reads with
//! `DescribeImageTags` for a repository of this registry). Nothing is computed from a request
//! and no tag is invented: a tag an entry does not carry is one that repository publishes no
//! release under, which is why an entry is held only for a repository whose tag list is known —
//! a repository with no entry is served instead, rather than refused on a list nothing here
//! has.
//!
//! A reference that addresses a DIGEST is not answered: a digest names content by its own
//! hash rather than a release the repository published, so the tags a repository publishes
//! state nothing about it.
//!
//! The same entries answer the OTHER spelling of the very same repository. The `docker` alias
//! is a MIRROR, so each of these images has a repository on the registry it is mirrored from,
//! which a reference may name with or without that registry's `library` namespace
//! ([`official_image`]); a mirror carries the releases of the repository it mirrors, so the
//! releases held here decide a reference through either registry rather than only the one
//! whose alias it spells.
//!
//! A READ: deciding a pull consults these entries and writes nothing, so a container start
//! cannot change what a later caller reads back.

use super::gallery_pull::GalleryReference;

/// One repository the gallery AWS serves publishes, whose image this emulator holds.
#[derive(Debug, Clone, Copy)]
pub struct PublishedRepository {
    /// The registry alias the repository is published under, which is the segment a reference
    /// carries after the gallery host.
    pub registry_alias: &'static str,
    /// The repository name, as a reference spells it after the alias.
    pub repository_name: &'static str,
    /// The tags the repository's gallery listing publishes a release under.
    pub image_tags: &'static [&'static str],
    /// The PROGRAM the image this repository publishes declares as its own — the argument
    /// vector its configuration's entry point and command name, which is what a container of
    /// it runs when the client that created the container names no program of its own.
    ///
    /// SOURCE: each image's own published default command, as the image documents it. The
    /// private registry answers the same question off the configuration blob a push stored
    /// (`::service_com_amazonaws_ecr_amazonec2containerregistry_v20150921::state::image_program`);
    /// this gallery holds the published images themselves, so what each of them declares is
    /// stated here beside the releases it publishes.
    pub image_program: &'static [&'static str],
}

/// What this catalogue says about one reference into a repository it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishedImage {
    /// The repository publishes a release under the tag the reference asks for.
    Published,
    /// The repository publishes no release under it, so the reference resolves to no image.
    NotPublished,
    /// The registry publishes no such repository AT ALL, so the reference names nothing for a
    /// tag to be asked of: the mirrored namespace's own catalogue does not list it
    /// ([`OFFICIAL_IMAGE_NAMES`]).
    NoSuchRepository,
}

/// Whether the MIRRORED namespace publishes a repository named `repository_name` — the name as
/// that namespace spells it, `library/<name>` — which is what tells a repository whose
/// releases are merely not held here from one that does not exist.
///
/// `None` for a name outside that namespace, about which this catalogue says nothing.
fn official_images_namespace_publishes(repository_name: &str) -> Option<bool> {
    let name = repository_name
        .strip_prefix(OFFICIAL_IMAGES_NAMESPACE)?
        .strip_prefix('/')?;
    Some(OFFICIAL_IMAGE_NAMES.contains(&name))
}

/// What the MIRROR answers for the release `image_tag` of its repository `repository_name`
/// (the name as that namespace spells it, `library/<name>`), and `None` for a name outside
/// that namespace, about which this catalogue says nothing.
///
/// The ONE reading of the mirror, which both spellings of a mirrored repository resolve
/// through ([`published_image`] for the gallery alias, [`official_image`] for the registry it
/// is mirrored from):
///
/// * a repository whose own entry is held here ([`published_repository`]) is decided by the
///   releases that entry carries — the tags it publishes name an image and any other tag
///   names none;
/// * a repository the namespace's published catalogue LISTS whose entry is not held is a
///   repository the gallery serves and whose releases this emulator does not enumerate, so
///   the reference is served: the mirror publishes that repository's releases, and refusing
///   one would answer a release the gallery does serve with no image;
/// * a name that catalogue does not list names no repository at all.
fn mirrored_release(repository_name: &str, image_tag: &str) -> Option<PublishedImage> {
    if let Some(published) = published_repository(DOCKER_OFFICIAL_IMAGES_ALIAS, repository_name) {
        return Some(if published.image_tags.contains(&image_tag) {
            PublishedImage::Published
        } else {
            PublishedImage::NotPublished
        });
    }
    Some(match official_images_namespace_publishes(repository_name)? {
        true => PublishedImage::Published,
        false => PublishedImage::NoSuchRepository,
    })
}

/// The manifest DIGEST of the release `image_tag` of the mirrored repository
/// `repository_name`, for a release the mirror publishes ([`mirrored_release`]) — and `None`
/// for every other.
///
/// Taken over the manifest the mirror publishes for that release ([`release_manifest`]), from
/// the repository as the MIRROR spells it, so one release resolves to one digest whichever
/// spelling a reference addresses it through. The program it states is the entry's where one
/// is held, and none for a repository whose image's configuration this emulator does not hold
/// — which is what [`published_image_program`] answers for it too.
fn mirrored_release_digest(repository_name: &str, image_tag: &str) -> Option<String> {
    if mirrored_release(repository_name, image_tag)? != PublishedImage::Published {
        return None;
    }
    let program = published_repository(DOCKER_OFFICIAL_IMAGES_ALIAS, repository_name)
        .map(|published| published.image_program);
    Some(super::manifest_digest(&release_manifest(
        DOCKER_OFFICIAL_IMAGES_ALIAS,
        repository_name,
        image_tag,
        program,
    )))
}

/// The entry for the repository `repository_name` of the registry `registry_alias`, or `None`
/// for every repository and alias this emulator holds no image of.
#[must_use]
pub fn published_repository(
    registry_alias: &str,
    repository_name: &str,
) -> Option<&'static PublishedRepository> {
    PUBLISHED_REPOSITORIES.iter().find(|published| {
        published.registry_alias == registry_alias && published.repository_name == repository_name
    })
}

/// The PROGRAM the image `reference` names declares as its own, for a reference into a
/// repository of this gallery whose image this emulator holds and under a tag that
/// repository publishes ([`PublishedRepository::image_program`]).
///
/// `None` for every reference this gallery states no image of — another alias, a repository
/// whose releases are not held here, and a release this gallery does not publish — because
/// nothing here says what such an image declares, and for a reference addressing a DIGEST,
/// which names a release rather than one of the published tags (see the module docs).
///
/// A READ of the published catalogue alone: it takes no store and changes nothing.
#[must_use]
pub fn published_image_program(reference: &GalleryReference) -> Option<Vec<String>> {
    let tag = reference.image_tag.as_deref()?;
    let published = published_repository(&reference.registry_alias, &reference.repository_name)?;
    if !published.image_tags.contains(&tag) {
        return None;
    }
    Some(
        published
            .image_program
            .iter()
            .map(|&word| word.to_string())
            .collect(),
    )
}

/// Whether the gallery publishes the image `reference` names, and `None` where nothing here
/// decides it: every repository of every alias but the mirrored one, as for any registry this
/// emulator holds no store for.
///
/// A reference under the mirrored alias is answered from that namespace's own published
/// catalogue ([`mirrored_release`]): the catalogue is a published fact, so what it lists is a
/// repository the gallery holds and what it does not list is no repository at all — neither is
/// a fact about this emulator's store.
///
/// A reference addressing a DIGEST is not answered either (see the module docs).
#[must_use]
pub fn published_image(reference: &GalleryReference) -> Option<PublishedImage> {
    let tag = reference.image_tag.as_deref()?;
    if let Some(published) =
        published_repository(&reference.registry_alias, &reference.repository_name)
    {
        return Some(if published.image_tags.contains(&tag) {
            PublishedImage::Published
        } else {
            PublishedImage::NotPublished
        });
    }
    // The mirrored namespace is the one this gallery's own alias for it carries, so only a
    // reference under THAT alias is answered from its catalogue.
    if reference.registry_alias != DOCKER_OFFICIAL_IMAGES_ALIAS {
        return None;
    }
    mirrored_release(&reference.repository_name, tag)
}

/// The repository name one of these entries carries for `repository_path` as the registry the
/// gallery MIRRORS those images from spells it: the bare `<name>` of a Docker Official Image,
/// or its full [`OFFICIAL_IMAGES_NAMESPACE`] path. `None` for a path under another namespace
/// of that registry, which names somebody else's repository there.
///
/// The ONE reading of that spelling, so what a reference through the mirrored registry names
/// and the release it resolves to cannot disagree ([`official_image`],
/// [`official_image_digest`]).
fn official_repository_name(repository_path: &str) -> Option<String> {
    match repository_path.split_once('/') {
        // The official images live in ONE namespace of that registry; a path under any other
        // namespace names somebody else's repository there.
        Some((namespace, name)) if namespace == OFFICIAL_IMAGES_NAMESPACE => {
            Some(format!("{OFFICIAL_IMAGES_NAMESPACE}/{name}"))
        }
        Some(_) => None,
        // A reference may name an official image without its namespace, which is the form a
        // container runtime completes with that namespace.
        None => Some(format!("{OFFICIAL_IMAGES_NAMESPACE}/{repository_path}")),
    }
}

/// Whether the same catalogue publishes the image a reference into the registry the gallery
/// MIRRORS those images from names: `repository_path` as that registry spells it (the bare
/// `<name>` of a Docker Official Image, or its full [`OFFICIAL_IMAGES_NAMESPACE`] path) under
/// the tag `image_tag`.
///
/// One repository, two spellings. The entries above are the gallery's mirror of the Docker
/// Official Images, and a mirror carries the releases of the repository it mirrors, so the
/// releases this emulator holds of such an image are the same whichever of the two registries
/// a reference addresses it through — which is what keeps one tag from naming an image under
/// one spelling and no image at all under the other.
///
/// `None` for every repository path nothing here decides: a path under another namespace of
/// that registry, which is left undecided exactly as a reference into an alias no image is
/// held of is. A path the namespace publishes NO repository under is answered, and so is one
/// it publishes whose releases this emulator does not enumerate ([`mirrored_release`]).
#[must_use]
pub fn official_image(repository_path: &str, image_tag: &str) -> Option<PublishedImage> {
    let repository_name = official_repository_name(repository_path)?;
    mirrored_release(&repository_name, image_tag)
}

/// The media type of the MANIFEST a release of one of these repositories is published as: the
/// OCI spelling, which is what an image manifest carries in its own `mediaType`.
const OCI_IMAGE_MANIFEST_MEDIA_TYPE: &str = "application/vnd.oci.image.manifest.v1+json";

/// The media type of the CONFIGURATION document that manifest's `config` descriptor addresses,
/// in the same OCI spelling as [`OCI_IMAGE_MANIFEST_MEDIA_TYPE`].
const OCI_IMAGE_CONFIG_MEDIA_TYPE: &str = "application/vnd.oci.image.config.v1+json";

/// The MANIFEST of one release this gallery publishes — the document a pull of that release
/// resolves to, which the release is identified by the digest of
/// ([`published_image_digest`]).
///
/// An OCI image manifest over ONE configuration document, whose descriptor's digest and size
/// are computed over the bytes beside it, so the manifest references nothing this emulator
/// does not hold. The upstream image's own bytes are not reachable from this process — this
/// emulator makes no outbound connection — so what the manifest states is what the catalogue
/// above holds for the release: WHICH release it is (in the annotation an OCI image carries
/// its reference name in) and the PROGRAM that image declares
/// ([`PublishedRepository::image_program`]), which is what a container of it runs. The same
/// derivation the private registry makes for an image it caches for an upstream reference.
///
/// `image_program` is `None` for a release of a repository whose own entry this emulator does
/// not hold: the mirror publishes that release, so the manifest identifies it, and the
/// configuration states no program of its own — nothing here holds the image's configuration
/// blob, so a container of it has no program of the image's to run.
///
/// Built from the repository as the MIRROR spells it and the tag, rather than from a reference
/// as written, so the two spellings of one mirrored release — through the gallery's own alias
/// and through the registry it mirrors from — resolve to ONE manifest and therefore one digest.
fn release_manifest(
    registry_alias: &str,
    repository_name: &str,
    image_tag: &str,
    image_program: Option<&[&str]>,
) -> String {
    let declared = match image_program {
        Some(program) => ::serde_json::json!({ "Entrypoint": program }),
        None => ::serde_json::json!({}),
    };
    let config = ::serde_json::json!({
        "mediaType": OCI_IMAGE_CONFIG_MEDIA_TYPE,
        "config": declared,
        "annotations": {
            "org.opencontainers.image.ref.name":
                format!("{registry_alias}/{repository_name}:{image_tag}"),
        },
    })
    .to_string();
    ::serde_json::json!({
        "schemaVersion": 2,
        "mediaType": OCI_IMAGE_MANIFEST_MEDIA_TYPE,
        "config": {
            "mediaType": OCI_IMAGE_CONFIG_MEDIA_TYPE,
            "digest": super::layer_digest(config.as_bytes()),
            "size": config.len(),
        },
        "layers": [],
    })
    .to_string()
}

/// The MANIFEST DIGEST of the release `reference` names, for a reference into a repository of
/// this gallery whose image this emulator holds and under a tag that repository publishes.
///
/// A pull resolves a reference to a manifest, and the digest of that manifest is what
/// identifies the image the puller got — which is why a compute service reports it for the
/// image a container ran. It is the `sha256` of the manifest's bytes
/// ([`super::manifest_digest`], the digest a pushed image of this registry is keyed by), taken
/// over the manifest this gallery publishes for the release ([`release_manifest`]): stable
/// across reads, distinct between releases, and the same whichever spelling of a mirrored
/// release a reference addresses it through ([`official_image_digest`]).
///
/// `None` for every reference this gallery states no image of — another alias, a release it
/// does not publish, and a reference addressing a DIGEST rather than a tag.
///
/// A READ of the published catalogue alone: it takes no store and changes nothing.
#[must_use]
pub fn published_image_digest(reference: &GalleryReference) -> Option<String> {
    let tag = reference.image_tag.as_deref()?;
    if let Some(published) =
        published_repository(&reference.registry_alias, &reference.repository_name)
    {
        return published.image_tags.contains(&tag).then(|| {
            super::manifest_digest(&release_manifest(
                published.registry_alias,
                published.repository_name,
                tag,
                Some(published.image_program),
            ))
        });
    }
    if reference.registry_alias != DOCKER_OFFICIAL_IMAGES_ALIAS {
        return None;
    }
    mirrored_release_digest(&reference.repository_name, tag)
}

/// The same digest for a reference into the registry the gallery MIRRORS those images from
/// ([`official_image`] for the two spellings one such repository carries).
///
/// One release, one manifest: the digest is taken over the mirror's own manifest for it, so a
/// reference that names the mirrored repository with or without that registry's namespace —
/// and the gallery reference to the same release — all report the one digest.
#[must_use]
pub fn official_image_digest(repository_path: &str, image_tag: &str) -> Option<String> {
    let repository_name = official_repository_name(repository_path)?;
    mirrored_release_digest(&repository_name, image_tag)
}

#[cfg(test)]
mod tests;
mod published_catalogue;
pub use published_catalogue::*;
