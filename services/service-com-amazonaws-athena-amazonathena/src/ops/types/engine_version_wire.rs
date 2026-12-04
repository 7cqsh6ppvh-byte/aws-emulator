// SPDX-License-Identifier: CC0-1.0

//! The `EngineVersion` shape as the WIRE carries it.
//!
//! Every answer that reports an engine version reports which engine FAMILY that version
//! belongs to (`Category`) beside the selected and the effective version — but the on-disk
//! model declares no such member on `EngineVersion`, so the shape cannot be declared through
//! `#[smithy_macros::smithy(shape = ...)]` at all (see `types::recorded_member_wire` for why,
//! and for what the macros below emit in the derive's place).
//!
//! The shape lives HERE, in a file no model refresh writes, rather than beside the other
//! shapes several operations reach (`types::shared_types`, which is rendered from the model and
//! rewritten whenever the model is refreshed): a declaration that has to carry a member the
//! model does not have cannot survive in a generated file. `types/mod.rs` re-exports this
//! module like every other, so `EngineVersion` resolves unchanged wherever it is named.
//!
//! What the extra member CARRIES is not decided here: it follows from the version a query or a
//! session actually runs on ([`crate::state::engine_version_category`]), so every answer
//! reports the family of the effective version rather than anything a request asked for.
#![allow(unused_imports)]

use super::*;

/// `SelectedEngineVersion`'s and `EffectiveEngineVersion`'s constraint traits, as the codegen
/// captures them: the `@length` both members' target shape declares
/// (`smithy_query(query="shape", shape="com.amazonaws.athena#EngineVersion")`).
///
/// One map, named by both members: the two share a target shape, so they share its bound.
#[allow(non_upper_case_globals)]
static M_ENGINE_VERSION_NAME_TRAITS: ::std::sync::LazyLock<::aws_smithy_schema::TraitMap> =
    ::std::sync::LazyLock::new(|| {
        let mut m = ::aws_smithy_schema::TraitMap::new();
        m.insert(::std::boxed::Box::new(
            ::aws_smithy_schema_server::constraints::LengthTrait::new(Some(1), Some(128)),
        ));
        m
    });

/// The engine version a query or a session runs on, as the wire carries it: the modelled
/// members, plus `Category`.
///
/// Member set, order and requiredness from
/// `smithy_query(query="shape", shape="com.amazonaws.athena#EngineVersion")`, plus `Category`,
/// which is RECORDED BEHAVIOUR rather than modelled. `Category` is declared `out`: the service
/// derives it from the effective version and only ever REPORTS it, so nothing a request
/// carries can set it.
#[derive(Debug, Clone, Default)]
pub struct EngineVersion {
    pub selected_engine_version: Option<String>,
    pub effective_engine_version: Option<String>,
    pub category: Option<String>,
}

ath_schema_and_codec!(
    EngineVersion,
    ENGINE_VERSION_SCHEMA,
    "com.amazonaws.athena#EngineVersion",
    "com.amazonaws.athena",
    "EngineVersion",
    (
        M_SELECTED_ENGINE_VERSION,
        selected_engine_version,
        "SelectedEngineVersion",
        0,
        opt,
        traits(M_ENGINE_VERSION_NAME_TRAITS),
        string
    ),
    (
        M_EFFECTIVE_ENGINE_VERSION,
        effective_engine_version,
        "EffectiveEngineVersion",
        1,
        opt,
        traits(M_ENGINE_VERSION_NAME_TRAITS),
        string
    ),
    (M_CATEGORY, category, "Category", 2, out, recorded(string)),
);
