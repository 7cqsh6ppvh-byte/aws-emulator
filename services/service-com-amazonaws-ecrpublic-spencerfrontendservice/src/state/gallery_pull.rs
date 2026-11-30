// SPDX-License-Identifier: CC0-1.0

//! The PULL a container runtime makes against this gallery, answered by the registry that
//! holds the images.
//!
//! A compute service starting a container has to FETCH the image its definition names, and a
//! reference whose host addresses this gallery addresses THIS registry:
//! `Repository$repositoryUri` is "the URI for the repository", built from "a universal prefix
//! and the registry alias" followed by the repository name, and a container runtime appends
//! the tag or the digest it wants to that URI. So the reference reads as `<alias>`,
//! `<repository>` and either a tag or a digest ([`parse_gallery_reference`]), and whether the
//! gallery serves it is decided HERE, against the repositories and tags this registry holds,
//! rather than by whoever is starting the container.
//!
//! TWO kinds of host address this gallery, and both have to be read, because a client
//! composes a reference on whichever of them it was given: an address this emulator answers
//! on ([`registry_address::names_this_emulator`]), which is what every URI this registry
//! PUBLISHES is built on ([`registry_address::published_gallery_authority`]) and the endpoint
//! a client pointed straight at this emulator reaches it by; and an authority that names a
//! public registry ([`registry_address::names_the_public_gallery`]) — the fixed
//! `public`.`ecr` labels over a zone, which covers the name AWS serves its own gallery at
//! ([`GALLERY_HOST`]) as a reference written BY HAND carries it. So the reference a client
//! builds from the URI the API handed it resolves to the very repository that URI names, and
//! so does one a container definition spells in AWS's own form.
//!
//! This registry's own STORE answers its own alias: an alias this registry was not assigned
//! names some other public registry ([`ComAmazonawsEcrpublicSpencerfrontendserviceState::is_this_registry`]
//! states the same thing for a request's `registryId`) — a registry of another account,
//! published in the gallery AWS serves and held nowhere in this emulator. So a reference into
//! one is not this STORE's to decide ([`serve_pull_in`] is asked for an alias
//! [`serves_registry_alias`] confirms), while a reference into a registry this emulator does
//! not hold is not answered at all — an absent store is not evidence that an image does not
//! exist.
//!
//! The store is not everything this gallery holds, though: the gallery AWS serves publishes
//! repositories of its OWN, and the releases of a few of them are held here as published facts
//! rather than in a store ([`published_images`]). So the whole of what this gallery makes of a
//! reference is one question ([`serve_reference_pull`]) — its own registry, then those
//! published repositories, and `None` for everything left undecided — and that is the question
//! a compute service about to start a container asks, so each of them decides a reference the
//! same way.
//!
//! A READ: deciding a pull consults the store and writes nothing, so a container start cannot
//! change what a later caller reads back from the gallery.

use super::*;

/// An image reference that addresses THIS gallery: which registry alias it names, which
/// repository, and whether it asks for a tag or a digest.
///
/// Read from the reference alone ([`parse_gallery_reference`]), so the repository a pull
/// resolves is the one the reference spells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryReference {
    /// The registry alias the reference names — the segment after the gallery host.
    pub registry_alias: String,
    /// The repository the reference names, as this registry keys one.
    pub repository_name: String,
    /// The tag the reference asks for, and `None` when it addresses a digest.
    pub image_tag: Option<String>,
    /// The digest the reference asks for, and `None` when it addresses a tag.
    pub image_digest: Option<String>,
}

impl GalleryReference {
    /// The `ImageIdentifier` this reference resolves through, which is the identifier a
    /// `DescribeImages` for the same image would carry.
    pub fn identifier(&self) -> ImageIdentifier {
        ImageIdentifier {
            image_digest: self.image_digest.clone(),
            image_tag: self.image_tag.clone(),
        }
    }
}

/// The tag a reference that names neither a tag nor a digest resolves to, which is the tag a
/// container runtime appends to a bare reference.
pub const DEFAULT_IMAGE_TAG: &str = "latest";

/// The separator a reference names a DIGEST after, as a registry client writes one
/// (`<repository>@sha256:<hex>`).
const DIGEST_SEPARATOR: &str = "@";

/// The reference `image` names when it addresses this gallery, and `None` for every other
/// reference — one in a private registry, in another registry altogether, or a bare name a
/// container runtime resolves against some other public registry.
///
/// The form is a `repositoryUri` of this registry with a tag or a digest appended:
/// `<gallery authority>/<registry alias>/<repository>[:<tag>|@<digest>]`, where the authority
/// either names a public registry or is an address this emulator answers on (see the module
/// docs). A reference naming no tag and no digest asks for [`DEFAULT_IMAGE_TAG`].
#[must_use]
pub fn parse_gallery_reference(image: &str) -> Option<GalleryReference> {
    let (host, rest) = image.trim().split_once('/')?;
    if !addresses_this_gallery(host) {
        return None;
    }
    let (registry_alias, path) = rest.split_once('/')?;
    if registry_alias.is_empty() || path.is_empty() {
        return None;
    }
    if let Some((repository_name, digest)) = path.split_once(DIGEST_SEPARATOR) {
        if repository_name.is_empty() || digest.is_empty() {
            return None;
        }
        return Some(GalleryReference {
            registry_alias: registry_alias.to_string(),
            repository_name: repository_name.to_string(),
            image_tag: None,
            image_digest: Some(digest.to_string()),
        });
    }
    // A tag is written after the LAST `:` of the path; a repository name carries none.
    let (repository_name, image_tag) = match path.rsplit_once(':') {
        Some((repository_name, tag)) if !repository_name.is_empty() && !tag.is_empty() => {
            (repository_name, tag.to_string())
        }
        Some(_) => return None,
        None => (path, DEFAULT_IMAGE_TAG.to_string()),
    };
    Some(GalleryReference {
        registry_alias: registry_alias.to_string(),
        repository_name: repository_name.to_string(),
        image_tag: Some(image_tag),
        image_digest: None,
    })
}

/// Whether the host of a container reference addresses THIS gallery: an address this emulator
/// answers on — which is what every URI this registry publishes is built on — or an authority
/// that names a public registry of the gallery AWS serves (see the module docs).
///
/// Which public registry such a reference names is decided by the alias segment that follows,
/// against the one alias this registry was assigned ([`serves_registry_alias`]).
fn addresses_this_gallery(host: &str) -> bool {
    registry_address::names_the_public_gallery(host) || registry_address::names_this_emulator(host)
}

/// Why this gallery did not serve a pull.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GalleryPullRefusal {
    /// Nothing in this registry answers to the reference: the message the repository's own
    /// lookup words for it.
    NotFound {
        /// Why no image was found, in this registry's own words.
        message: String,
    },
}

/// Whether `registry_alias` is the alias THIS gallery was assigned, which is what makes a
/// reference carrying it one this registry has an answer for.
///
/// An alias this registry was not assigned names some other public registry (see the module
/// docs), so a caller deciding a pull for a container it is about to start reads this first:
/// what this gallery holds decides a reference into THIS gallery, while a reference into a
/// registry this emulator does not hold is not its to answer at all. An engine carrying no
/// gallery store has no registry here for any alias to name.
#[must_use]
pub fn serves_registry_alias<Eng: Send + Sync + 'static>(
    engine: &Eng,
    registry_alias: &str,
) -> bool {
    service_state(engine).is_some_and(|state| state.lock().is_this_registry(registry_alias))
}

/// Serve the pull of `reference` from this gallery: the manifest DIGEST the registry resolved
/// it to when it holds the image the reference names, and the refusal it words otherwise.
///
/// The digest is what this registry stored the manifest under, so a compute service pulling
/// for a container reports the image it really fetched (`Container$imageDigest` in Amazon ECS
/// is "The container image manifest digest"). `None` comes back where no store of this
/// service is there to resolve one.
///
/// A READ — nothing about the registry changes — so a caller may decide a pull for a container
/// it is about to start without changing what a later reader sees. An engine carrying no
/// gallery store at all says nothing about an image, so the pull is not refused on it.
pub fn serve_pull<Eng: Send + Sync + 'static>(
    engine: &Eng,
    reference: &GalleryReference,
) -> Result<Option<String>, GalleryPullRefusal> {
    let Some(state) = service_state(engine) else {
        return Ok(None);
    };
    serve_pull_in(&state, reference)
}

/// [`serve_pull`], decided from the store a caller already HOLDS.
///
/// A compute service standing in for a container runtime does not always hold the engine when
/// the pull happens — a pull a workload's own clock owes is decided from the handles that
/// service took earlier — and this is the SAME store the engine-borne entry point resolves,
/// so a pull decided through either answers alike (the private registry's
/// `registry_pull::PullPlane` keeps its handles for the same reason).
pub fn serve_pull_in(
    state: &::engine::ServiceState<ComAmazonawsEcrpublicSpencerfrontendserviceState>,
    reference: &GalleryReference,
) -> Result<Option<String>, GalleryPullRefusal> {
    let store = state.lock();
    if !store.is_this_registry(&reference.registry_alias) {
        // A registry alias this registry was not assigned names no repository OF THIS
        // registry at all, so what the gallery holds for the reference is nothing — worded
        // as this registry words a repository name it does not hold, over the whole path the
        // reference named. A caller that must not decide an image of another registry asks
        // [`serves_registry_alias`] before it asks for the pull.
        return Err(GalleryPullRefusal::NotFound {
            message: store.repository_not_found_message(&foreign_repository_path(reference)),
        });
    }
    let Some(repository) = store.repositories.get(&reference.repository_name) else {
        return Err(GalleryPullRefusal::NotFound {
            message: store.repository_not_found_message(&reference.repository_name),
        });
    };
    repository
        .resolve_identifier(&reference.identifier())
        .map(|image| Some(image.digest.clone()))
        .map_err(|problem| GalleryPullRefusal::NotFound {
            message: unresolved_identifier_message(problem, &reference.identifier()),
        })
}

/// What THIS EMULATOR'S gallery makes of the container reference `image`: the manifest digest
/// the registry it addresses resolved it to, the refusal that registry words, and `None` for
/// every reference no registry of this gallery answers for — one into a private registry, into
/// another account's public registry, or a bare name of some other registry altogether.
///
/// TWO registries of this gallery answer a reference: the one this emulator holds the STORE of,
/// under the alias it was assigned ([`serve_pull_in`]), and the repositories the gallery AWS
/// serves publishes ITSELF, whose releases this emulator holds ([`published_images`]) — which
/// is why a caller does not ask [`serves_registry_alias`] and then stop. A repository of the
/// mirrored namespace whose releases are not held here is left undecided exactly as before: an
/// absent store is not evidence that an image does not exist.
///
/// The ONE question a compute service about to start a container asks this gallery, so each
/// service decides a reference the same way rather than keeping a reading of its own.
///
/// A READ: it consults the store and the published catalogue and writes nothing.
pub fn serve_reference_pull(
    state: &::engine::ServiceState<ComAmazonawsEcrpublicSpencerfrontendserviceState>,
    image: &str,
) -> Option<Result<Option<String>, GalleryPullRefusal>> {
    let reference = parse_gallery_reference(image)?;
    // Read, and the guard dropped, before anything else is asked: the arms below take the
    // store again.
    let holds_the_alias = state.lock().is_this_registry(&reference.registry_alias);
    if holds_the_alias {
        return Some(serve_pull_in(state, &reference));
    }
    Some(match published_images::published_image(&reference)? {
        // A release the gallery publishes resolves to the manifest it publishes for it, and
        // that manifest's digest is what the puller got.
        published_images::PublishedImage::Published => {
            Ok(published_images::published_image_digest(&reference))
        }
        published_images::PublishedImage::NotPublished => Err(GalleryPullRefusal::NotFound {
            message: unresolved_identifier_message(
                IdentifierProblem::ImageNotFound,
                &reference.identifier(),
            ),
        }),
        published_images::PublishedImage::NoSuchRepository => {
            let message = state
                .lock()
                .repository_not_found_message(&foreign_repository_path(&reference));
            Err(GalleryPullRefusal::NotFound { message })
        }
    })
}

/// The path a reference names in a registry that is NOT the one this emulator holds the store
/// of: the alias it addresses and the repository under it, which is the whole name such a
/// reference asked for.
fn foreign_repository_path(reference: &GalleryReference) -> String {
    format!("{}/{}", reference.registry_alias, reference.repository_name)
}

/// What this registry states for an identifier that resolves to no image of a repository the
/// reference names: the reason the lookup gave and the identifier as it was asked for, which
/// is the pair every read of this registry reports such a failure as.
fn unresolved_identifier_message(
    problem: IdentifierProblem,
    identifier: &ImageIdentifier,
) -> String {
    format!(
        "{}: {}",
        problem.failure_reason(),
        identifier_description(identifier)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the reference table: the case's reference, and the reference it names —
    /// `None` for one that names no repository of THIS gallery.
    struct Row {
        image: &'static str,
        expected: Option<GalleryReference>,
    }

    /// The reference a row expects, built the way the reading answers one.
    fn names(alias: &str, repository: &str, tag: Option<&str>, digest: Option<&str>) -> GalleryReference {
        GalleryReference {
            registry_alias: alias.to_string(),
            repository_name: repository.to_string(),
            image_tag: tag.map(str::to_string),
            image_digest: digest.map(str::to_string),
        }
    }

    /// RULE: a reference is read as this gallery's only when its host addresses this gallery —
    /// an address this emulator answers on, or an authority that names a public registry of
    /// the gallery AWS serves — and the alias, repository and tag or digest are read out of
    /// the reference itself.
    #[test]
    fn a_gallery_reference_is_read_out_of_the_path() {
        let rows = [
            Row {
                image: "public.ecr.aws/alias/app:1.2",
                expected: Some(names("alias", "app", Some("1.2"), None)),
            },
            Row {
                // The authority a `repositoryUri` this registry published carries: the fixed
                // public-registry labels over a zone this emulator answers in, which a client
                // appends a tag to.
                image: "public.ecr.localhost:9297/alias/app:1.2",
                expected: Some(names("alias", "app", Some("1.2"), None)),
            },
            Row {
                // An endpoint a client pointed straight at this emulator reaches it by.
                image: "127.0.0.1:9297/alias/app:1.2",
                expected: Some(names("alias", "app", Some("1.2"), None)),
            },
            Row {
                image: "emulator.invalid/alias/team/app@sha256:abc",
                expected: Some(names("alias", "team/app", None, Some("sha256:abc"))),
            },
            Row {
                image: "localhost:39355/alias/app",
                expected: Some(names("alias", "app", Some(DEFAULT_IMAGE_TAG), None)),
            },
            Row {
                // A reference naming no tag asks for the tag a container runtime appends.
                image: "public.ecr.aws/alias/team/app",
                expected: Some(names("alias", "team/app", Some(DEFAULT_IMAGE_TAG), None)),
            },
            Row {
                // The host is a host name, so its case does not change which registry it
                // names.
                image: "PUBLIC.ECR.AWS/alias/app",
                expected: Some(names("alias", "app", Some(DEFAULT_IMAGE_TAG), None)),
            },
            Row {
                image: "public.ecr.aws/alias/app@sha256:abc",
                expected: Some(names("alias", "app", None, Some("sha256:abc"))),
            },
            Row {
                image: "public.ecr.aws/alias",
                expected: None,
            },
            Row {
                image: "public.ecr.aws/alias/",
                expected: None,
            },
            Row {
                image: "quay.io/alias/app:1",
                expected: None,
            },
            Row {
                // A registry an operator runs on a routable address of their own is no
                // gallery of this emulator's.
                image: "10.1.2.3:5000/alias/app:1",
                expected: None,
            },
            Row {
                image: "app:1",
                expected: None,
            },
            Row {
                image: "000000000000.dkr.ecr.us-east-1.amazonaws.com/app:1",
                expected: None,
            },
        ];
        for Row { image, expected } in &rows {
            let rendered = parse_gallery_reference(image);
            assert_eq!(
                rendered, *expected,
                "case {image:?}: expected {expected:?}, got {rendered:?}"
            );
        }
    }
}
