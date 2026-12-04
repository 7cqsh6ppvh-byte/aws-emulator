// SPDX-License-Identifier: CC0-1.0

//! RETIRED: `ImageDetail` is declared by the model again.
//!
//! This module held a local declaration of `com.amazonaws.ecrpublic#ImageDetail`, generated
//! from the overlay model `smithy-model/local-additions.json`, for one member AWS answered
//! with and the model snapshot of the day did not declare: `repositoryType`, the registry
//! tier of the repository an image sits in.
//!
//! The refreshed snapshot declares that member itself — `ImageDetail$repositoryType`,
//! targeting the `RepositoryType` enum — so the local declaration has given way to the
//! modelled shape, which is the outcome `smithy-model/LOCAL-ADDITIONS.md` named for exactly
//! this case. `ImageDetail` is now the generated one in `describe_images_types`, the value
//! catalogue is the generated `REPOSITORY_TYPE_VALUES` in `shared_types`, and
//! `types/mod.rs` declares this module no longer, so nothing here is compiled.
//!
//! What this service reports the member AS is `crate::state::DEFAULT_REPOSITORY_TYPE`,
//! pinned by `tests/all/image_detail_repository_type.rs`.
