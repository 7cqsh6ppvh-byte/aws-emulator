// SPDX-License-Identifier: CC0-1.0

//! EMPTY. The URI a repository created under a pull through cache rule's prefix is published
//! at is read by `crate::repository_registry_uri`
//! (`the_reported_uri_is_the_reference_a_client_pulls_the_image_by`, over its
//! `PREFIXED_REPOSITORIES` rows): that suite registers the rule, creates
//! `<ecrRepositoryPrefix>/<upstream image path>` in each of four partitions' Regions, asserts
//! the published layout, and then follows the value the way a container client does. The
//! layout itself across every operation that reports a `Repository` is
//! `crate::repository_uri_registry_layout`, and the mirror the registry mints itself is
//! `crate::cached_repository_registry_address`.
//!
//! One question has ONE suite, so nothing is added here: an earlier revision of this change
//! drove that same sequence a second time, which asserted nothing the three suites above do
//! not already assert.
