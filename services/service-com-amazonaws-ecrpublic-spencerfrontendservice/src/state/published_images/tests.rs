// SPDX-License-Identifier: CC0-1.0

//! What the mirror's published catalogue and this emulator's own entries decide about a
//! reference ([`super`]), case by case.

use super::*;

/// The reference a case asks about, built as the gallery's own reading answers one.
fn reference(alias: &str, repository: &str, tag: Option<&str>, digest: Option<&str>) -> GalleryReference {
    GalleryReference {
        registry_alias: alias.to_string(),
        repository_name: repository.to_string(),
        image_tag: tag.map(str::to_string),
        image_digest: digest.map(str::to_string),
    }
}

/// RULE: the program an image of this gallery declares is the one its published entry
/// states ([`PublishedRepository::image_program`]), for a reference into a repository whose
/// entry this emulator holds and under a tag that entry publishes — and nothing is stated
/// for every other reference: a release the entry does not publish, a repository the mirror
/// serves whose entry is not held (this emulator holds no configuration blob of its image),
/// another alias, and a reference addressing a digest each declare nothing.
#[test]
fn a_published_image_declares_the_program_its_entry_states() {
    let shell = Some(vec!["sh".to_string()]);
    // (case, the reference, the program the image declares)
    let rows: &[(&str, GalleryReference, Option<Vec<String>>)] = &[
        (
            "a release of a held repository",
            reference("docker", "library/busybox", Some("1.36"), None),
            shell.clone(),
        ),
        (
            "another release of the same repository",
            reference("docker", "library/busybox", Some("musl"), None),
            shell.clone(),
        ),
        (
            "a held repository whose image runs a server",
            reference("docker", "library/nginx", Some("1.29"), None),
            Some(vec![
                "nginx".to_string(),
                "-g".to_string(),
                "daemon off;".to_string(),
            ]),
        ),
        (
            "the other held server image",
            reference("docker", "library/httpd", Some("2.4-alpine"), None),
            Some(vec!["httpd-foreground".to_string()]),
        ),
        (
            "another variant release of that same repository",
            reference("docker", "library/busybox", Some("glibc"), None),
            shell.clone(),
        ),
        (
            "a tag the held repository publishes no release under",
            reference("docker", "library/busybox", Some("no-such-release"), None),
            None,
        ),
        (
            "a repository the mirror lists whose entry is not held",
            reference("docker", "library/python", Some("3.12"), None),
            None,
        ),
        (
            "a repository of another alias",
            reference("someone", "library/busybox", Some("1.36"), None),
            None,
        ),
        (
            "a reference addressing a digest",
            reference("docker", "library/busybox", None, Some("sha256:abc")),
            None,
        ),
    ];
    for (case, reference, expected) in rows {
        let declared = published_image_program(reference);
        assert_eq!(
            declared, *expected,
            "case {case:?}: expected {expected:?}, got {declared:?}"
        );
    }

    // EVERY held repository states a program: an entry that stated none would leave a
    // container of its image with nothing to run while the gallery holds the image.
    for published in PUBLISHED_REPOSITORIES {
        assert!(
            !published.image_program.is_empty(),
            "the repository {:?} must state the program its image declares",
            published.repository_name
        );
    }
}

/// RULE: the mirror's own published catalogue decides a reference into it — a repository
/// that catalogue lists is served, since the gallery publishes that repository's releases,
/// and a name it does not list names no repository at all — while the entries this emulator
/// holds refine the repositories they are held for: there a published tag names an image
/// and any other tag names none. An alias no registry here answers for, a path outside the
/// mirrored namespace and a reference that addresses a digest are not answered at all.
#[test]
fn the_mirrors_catalogue_decides_a_reference_and_a_held_entry_refines_it() {
    // (case, the reference, what the catalogue says)
    let rows: &[(&str, GalleryReference, Option<PublishedImage>)] = &[
        (
            "a release of a repository whose entry is held",
            reference("docker", "library/busybox", Some("1.36"), None),
            Some(PublishedImage::Published),
        ),
        (
            "the moving channel of such a repository",
            reference("docker", "library/nginx", Some("latest"), None),
            Some(PublishedImage::Published),
        ),
        (
            "a variant release of such a repository",
            reference("docker", "library/httpd", Some("2.4-alpine"), None),
            Some(PublishedImage::Published),
        ),
        (
            "the platform channel of a repository the catalogue lists, with no entry held",
            reference("docker", "library/hello-world", Some("linux"), None),
            Some(PublishedImage::Published),
        ),
        (
            "the moving channel of that same repository",
            reference("docker", "library/hello-world", Some("latest"), None),
            Some(PublishedImage::Published),
        ),
        (
            "a minor release of another such repository",
            reference("docker", "library/alpine", Some("3.21"), None),
            Some(PublishedImage::Published),
        ),
        (
            "a patch release of it, which no held tag list could enumerate",
            reference("docker", "library/alpine", Some("3.21.4"), None),
            Some(PublishedImage::Published),
        ),
        (
            "a release of a third such repository",
            reference("docker", "library/python", Some("3.12"), None),
            Some(PublishedImage::Published),
        ),
        (
            "a tag a held entry publishes no release under",
            reference("docker", "library/busybox", Some("no-such-release"), None),
            Some(PublishedImage::NotPublished),
        ),
        (
            "a version a held entry publishes no release under",
            reference("docker", "library/nginx", Some("0.1"), None),
            Some(PublishedImage::NotPublished),
        ),
        (
            "a repository that namespace publishes none of",
            reference("docker", "library/no-such-official-image", Some("1"), None),
            Some(PublishedImage::NoSuchRepository),
        ),
        (
            "a path under another namespace of the mirrored registry's alias",
            reference("docker", "someone/no-such-official-image", Some("1"), None),
            None,
        ),
        (
            "an alias no image is held of",
            reference("amazonlinux", "amazonlinux", Some("2023"), None),
            None,
        ),
        (
            "a digest, which names content rather than a release",
            reference("docker", "library/busybox", None, Some("sha256:abc")),
            None,
        ),
    ];
    for (case, asked, expected) in rows {
        let answered = published_image(asked);
        assert_eq!(
            answered, *expected,
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
        // A release the mirror publishes resolves to a manifest of its own, whether or not
        // an entry is held for its repository; everything else resolves to none.
        let digest = published_image_digest(asked);
        assert_eq!(
            digest.is_some(),
            *expected == Some(PublishedImage::Published),
            "case {case:?}: expected a digest only for a published release, got {digest:?}"
        );
    }
}

/// Every entry has to be reachable by the alias and repository a reference spells, and
/// carry at least one tag — an entry with none would hold no release at all and so refuse
/// every reference into a repository this emulator does hold the image of.
#[test]
fn every_published_entry_is_reachable_and_holds_releases() {
    for published in PUBLISHED_REPOSITORIES {
        let found = published_repository(published.registry_alias, published.repository_name);
        assert!(
            found.is_some(),
            "case {}/{}: the entry must be reachable by the reference's own spelling",
            published.registry_alias,
            published.repository_name
        );
        assert!(
            !published.image_tags.is_empty(),
            "case {}/{}: expected at least one published tag, got none",
            published.registry_alias,
            published.repository_name
        );
    }
}

/// RULE: the mirror decides a reference into the repository it carries an image FROM as
/// well — with or without that registry's namespace — exactly as it decides one through the
/// gallery alias: a held entry's releases decide its own repository, a repository the
/// published catalogue merely lists is served, a name that catalogue does not list names no
/// repository there, and a path under another namespace is left undecided.
///
/// The rows differ along the spelling of the path, the repository named, and whether the
/// tag asked for is one a held entry publishes; `library/httpd` is a repository the table
/// above does not reach through this spelling.
#[test]
fn a_mirrored_repositorys_other_spelling_is_decided_the_same_way() {
    // (case, repository path, tag, what the catalogue says)
    let rows: &[(&str, &str, &str, Option<PublishedImage>)] = &[
        (
            "the bare name of a held repository, on a published release",
            "busybox",
            "1.36",
            Some(PublishedImage::Published),
        ),
        (
            "the namespaced path of a held repository, on a published release",
            "library/busybox",
            "1.36",
            Some(PublishedImage::Published),
        ),
        (
            "the moving channel of a held repository",
            "library/httpd",
            "latest",
            Some(PublishedImage::Published),
        ),
        (
            "a variant release of a held repository",
            "nginx",
            "1.27-alpine",
            Some(PublishedImage::Published),
        ),
        (
            "a tag the held repository publishes no release under",
            "busybox",
            "no-such-release",
            Some(PublishedImage::NotPublished),
        ),
        (
            "the same under the namespaced spelling",
            "library/nginx",
            "no-such-release",
            Some(PublishedImage::NotPublished),
        ),
        (
            "a repository the catalogue lists whose entry is not held",
            "library/python",
            "3.12",
            Some(PublishedImage::Published),
        ),
        (
            "the bare name of another such repository",
            "maven",
            "3",
            Some(PublishedImage::Published),
        ),
        (
            "a bare name that namespace publishes no repository under",
            "no-such-official-image",
            "1.0",
            Some(PublishedImage::NoSuchRepository),
        ),
        (
            "the same under the namespaced spelling",
            "library/no-such-official-image",
            "1.0",
            Some(PublishedImage::NoSuchRepository),
        ),
        (
            "a path under somebody else's namespace of that registry",
            "someone/busybox",
            "1.36",
            None,
        ),
        (
            "a path under somebody else's namespace naming no official image either",
            "someone/no-such-official-image",
            "1.0",
            None,
        ),
    ];
    for (case, repository_path, image_tag, expected) in rows {
        let answered = official_image(repository_path, image_tag);
        assert_eq!(
            answered, *expected,
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
        // ONE RELEASE, ONE MANIFEST: a release the mirror publishes resolves to the same
        // digest through this spelling as through the gallery alias, and every other
        // reference resolves to none.
        let digest = official_image_digest(repository_path, image_tag);
        let through_the_alias = official_repository_name(repository_path)
            .and_then(|name| {
                published_image_digest(&reference(
                    "docker",
                    &name,
                    Some(image_tag),
                    None,
                ))
            });
        assert_eq!(
            digest, through_the_alias,
            "case {case:?}: expected both spellings to resolve one digest, got {digest:?} \
                 and {through_the_alias:?}"
        );
    }
}

/// RULE: a mirrored entry carries one tag per RELEASE BRANCH of the image it holds, and a
/// branch tag names the ONE release under either spelling of that repository — the gallery
/// alias that mirrors it and the registry it is mirrored from, with or without that
/// registry's namespace — so the catalogue publishes it for each and resolves all of them to
/// one manifest digest.
///
/// Asserted over EVERY branch tag the entry lists rather than over a named release, so a
/// branch the server cut after this list was written is covered the moment it is carried:
/// each one also has the Alpine-based variant that image publishes beside it, which is what
/// a half-added branch would be missing.
#[test]
fn every_release_branch_of_a_mirrored_entry_is_published_under_either_spelling() {
    let entry = published_repository(DOCKER_OFFICIAL_IMAGES_ALIAS, "library/nginx")
        .expect("the gallery holds the mirrored nginx image");
    // The branch tags of that entry: a release family of the server's `1.x` series, as its
    // own tag list spells them, rather than a moving channel or a variant alone.
    let branches: Vec<&str> = entry
        .image_tags
        .iter()
        .copied()
        .filter(|tag| {
            tag.strip_prefix("1.")
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(char::is_numeric))
        })
        .collect();
    assert!(
        branches.len() > 1,
        "case {:?}: expected the entry to carry the server's release branches, got {:?}",
        entry.repository_name,
        entry.image_tags
    );
    for branch in branches {
        let variant = format!("{branch}-alpine");
        assert!(
            entry.image_tags.contains(&variant.as_str()),
            "case {branch:?}: expected the Alpine-based variant {variant:?} of the branch \
                 beside it, got {:?}",
            entry.image_tags
        );
        for tag in [branch, variant.as_str()] {
            let gallery = reference(
                DOCKER_OFFICIAL_IMAGES_ALIAS,
                entry.repository_name,
                Some(tag),
                None,
            );
            let through_gallery = published_image(&gallery);
            assert_eq!(
                through_gallery,
                Some(PublishedImage::Published),
                "case {tag:?}: expected the gallery's mirror to publish it, got \
                     {through_gallery:?}"
            );
            let digest = published_image_digest(&gallery);
            assert!(
                digest.is_some(),
                "case {tag:?}: expected the release to resolve to a manifest digest"
            );
            for path in ["nginx", "library/nginx"] {
                let mirrored = official_image(path, tag);
                assert_eq!(
                    mirrored,
                    Some(PublishedImage::Published),
                    "case {tag:?}: expected {path:?} on the mirrored registry to publish \
                         it too, got {mirrored:?}"
                );
                let mirrored_digest = official_image_digest(path, tag);
                assert_eq!(
                    mirrored_digest, digest,
                    "case {tag:?}: expected {path:?} to resolve the one release's digest \
                         {digest:?}, got {mirrored_digest:?}"
                );
            }
        }
    }
}

/// Every repository this emulator holds an image of under the mirrored alias is a
/// repository that namespace PUBLISHES: the entries are its mirror of those images, so a
/// held entry the catalogue did not list would answer "no such repository" for the very
/// reference it holds the image for.
#[test]
fn every_held_mirrored_entry_is_a_repository_that_namespace_publishes() {
    for published in PUBLISHED_REPOSITORIES
        .iter()
        .filter(|published| published.registry_alias == DOCKER_OFFICIAL_IMAGES_ALIAS)
    {
        assert_eq!(
            official_images_namespace_publishes(published.repository_name),
            Some(true),
            "case {}: expected the mirrored namespace to publish the held repository, \
                 its catalogue does not list it",
            published.repository_name
        );
    }
}
