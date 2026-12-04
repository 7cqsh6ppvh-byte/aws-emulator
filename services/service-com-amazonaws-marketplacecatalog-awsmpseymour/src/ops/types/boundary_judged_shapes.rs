// SPDX-License-Identifier: CC0-1.0

//! The two shapes of this service whose members are judged by a HANDLER rather than at
//! the dispatch boundary: `Entity` and `Sort`.
//!
//! WHY THEY ARE DECLARED HERE. Every other shape of this service carries its modelled
//! constraints onto the boundary walk, which refuses a value failing one before any
//! handler runs — a pre-dispatch refusal, which takes the protocol's own 400. A member
//! this service judges against a rule of its OWN is `skip_validation` on the shape that
//! declares it, so the HANDLER judges it and answers the modelled `ValidationException`
//! with its 422 (`crate::service::EmulatedService::override_refusal` states the division).
//! Four members of these two shapes are such members:
//!
//! * `Entity$Type` addresses an entity type at a SCHEMA VERSION (`AmiProduct@1.0`), the
//!   form the service accepts and publishes, where the modelled `EntityType` `@pattern`
//!   (`^[a-zA-Z]+$`) admits no separator at all
//!   (`crate::state::check_entity_type_reference`,
//!   `crate::state::ENTITY_TYPE_REFERENCE_PATTERN`);
//! * `Entity$Identifier` is an entity id optionally at a revision, or the
//!   `$<ChangeName>.Entity.Identifier` reference by which one change of a change set names
//!   the entity another change creates — both outside the modelled `Identifier`
//!   `@pattern` (`^[\w\-@]+$`) in the characters they admit
//!   (`crate::state::is_entity_identifier`, `crate::state::ENTITY_IDENTIFIER_PATTERN`);
//! * `Sort$SortBy` is one of the attributes the list being called orders by, a set the
//!   modelled `@pattern` cannot state (`crate::state::invalid_sort_by`);
//! * `Sort$SortOrder` keeps its modelled enum, which the boundary enforces.
//!
//! WHY THEY ARE NOT IN `shared_types.rs`. That file carries `@generated`: a model update
//! renders it afresh from the snapshot, which carries no record of which members a
//! handler judges, so the four `skip_validation` entries above are dropped from it — and
//! with them the 422 those members are refused with. They live here instead, in a module
//! the generator does not write, and `shared_types.rs` re-exports the two types, so
//! `use super::types::*` in a handler resolves them exactly as it resolves a rendered
//! shape. A refresh that renders its own `Entity` or `Sort` into `shared_types.rs` is a
//! duplicate definition the compiler points at: drop the rendered declaration and leave
//! the re-export of the local one in its place.
//!
//! WHERE THIS MODULE IS DECLARED: `src/ops/types_local/mod.rs`, reached as
//! [`crate::service::types_local`], for the reason that module states — `types/mod.rs`
//! carries `@generated` too, so a refresh would drop a hand-authored module's `mod` line
//! from it.
#![allow(unused_imports)]

// Reached by its absolute path rather than through `super`, because this module is
// declared from `crate::service::types_local`.
use crate::ops::types::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-marketplacecatalog-awsmpseymour.json");

#[smithy_macros::smithy(
    shape = "com.amazonaws.marketplacecatalog#Entity",
    skip_validation = ["Type", "Identifier"]
)]
#[derive(Debug, Clone, Default)]
pub struct Entity {
    pub r#type: String,
    pub identifier: Option<String>,
}

#[smithy_macros::smithy(
    shape = "com.amazonaws.marketplacecatalog#Sort",
    skip_validation = ["SortBy"]
)]
#[derive(Debug, Clone, Default)]
pub struct Sort {
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
}
