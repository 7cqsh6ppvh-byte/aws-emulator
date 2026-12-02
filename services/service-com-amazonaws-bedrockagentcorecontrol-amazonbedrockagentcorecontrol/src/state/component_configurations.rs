// SPDX-License-Identifier: CC0-1.0

//! How a configuration bundle's component configuration documents are STORED.
//!
//! `ComponentConfiguration$configuration` is "the configuration values as a
//! flexible JSON document" (`smithy_query doc shape=ComponentConfiguration
//! member=configuration`), and the model constrains neither its shape nor the
//! types of the values inside it. What the service DOES with the document it is
//! handed is therefore recorded behaviour: a bundle committed with a boolean and
//! a number in a component's configuration reads back with those leaves as the
//! strings `"true"` and `"7"` — every scalar leaf of a stored configuration is
//! its string rendering.
//!
//! So the normalisation happens once, where a bundle's components are WRITTEN
//! ([`stored_components`]), rather than in each reader: `CreateConfigurationBundle`
//! and `UpdateConfigurationBundle` are the two writes, and
//! `GetConfigurationBundle`, `GetConfigurationBundleVersion` and a later update's
//! inheritance of its parent's components all report what the write stored. A
//! reader that stringified on the way out would leave the store holding a
//! document no read ever reports.
//!
//! The walk is BOUNDED ([`MAX_COMPONENT_CONFIGURATION_DEPTH`]): how deeply a
//! document nests is the CALLER's choice, so the depth the normalisation descends
//! to is this service's rather than the serving thread's stack.

use std::collections::BTreeMap;

use ::aws_smithy_types::Document;

use crate::ops::types::ComponentConfiguration;

/// How deep into a component's configuration the normalisation descends.
///
/// The walk below is recursive over a document whose nesting the CALLER chooses,
/// and recursion on caller-controlled depth is what a bound is for: past this
/// depth the walk stops descending and keeps the subtree exactly as it came, which
/// is what the store would hold if nothing normalised it at all — so no request
/// can drive the recursion deeper than this however it nests its document.
///
/// It is one level past the deepest document the request boundary ADMITS: the
/// protocol walk refuses a body nesting deeper than its own limit of 127 before any
/// handler runs ("input nests deeper than the limit of 127", the modelled
/// `ValidationException`), so every document that reaches this walk is normalised to
/// its leaves and the bound is never the reason a leaf is left alone. It is stated
/// here all the same, because a bound that depends on another layer's limit is one
/// an edit to that layer can remove.
pub const MAX_COMPONENT_CONFIGURATION_DEPTH: usize = 128;

/// The components a write of a bundle stores, from the map the request carried:
/// the caller's component identifiers as the keys the store orders its map by,
/// each configuration normalised by [`stored_configuration`].
pub fn stored_components(
    submitted: impl IntoIterator<Item = (String, ComponentConfiguration)>,
) -> BTreeMap<String, ComponentConfiguration> {
    submitted
        .into_iter()
        .map(|(identifier, component)| {
            (
                identifier,
                ComponentConfiguration {
                    configuration: stored_configuration(
                        component.configuration,
                        MAX_COMPONENT_CONFIGURATION_DEPTH,
                    ),
                },
            )
        })
        .collect()
}

/// One component's configuration document as it is stored: the same structure,
/// with every scalar LEAF rendered as a string.
///
/// A document's objects and arrays are the structure of the configuration and are
/// kept as they are, walked to the leaves so a nested value is stored the same way
/// a top-level one is. A leaf that is already a string is stored unchanged; a
/// boolean becomes `true`/`false` and a number its own decimal rendering. A null
/// leaf has no string rendering — JSON's null is the absence of a value rather
/// than a value of its own — so it is stored as it came.
///
/// `remaining_depth` is how many levels further the walk may descend
/// ([`MAX_COMPONENT_CONFIGURATION_DEPTH`] at the top of a document): at zero the
/// value is stored as it came, structure and all, rather than descended into.
fn stored_configuration(configuration: Document, remaining_depth: usize) -> Document {
    let Some(deeper) = remaining_depth.checked_sub(1) else {
        return configuration;
    };
    match configuration {
        Document::Object(members) => Document::Object(
            members
                .into_iter()
                .map(|(name, value)| (name, stored_configuration(value, deeper)))
                .collect(),
        ),
        Document::Array(values) => Document::Array(
            values
                .into_iter()
                .map(|value| stored_configuration(value, deeper))
                .collect(),
        ),
        Document::Bool(value) => Document::String(value.to_string()),
        Document::Number(value) => Document::String(rendered_number(value)),
        Document::String(value) => Document::String(value),
        Document::Null => Document::Null,
    }
}

/// A numeric leaf as its own decimal rendering: a whole number carries no
/// fractional part (`7`, not `7.0`), and a fractional one is rendered as the
/// double it is.
///
/// `aws_smithy_types::Number` keeps which of the three JSON numeric spellings the
/// document carried, so each is rendered in its own: that is what makes the
/// stored string the number the caller wrote rather than a re-formatting of it.
fn rendered_number(value: ::aws_smithy_types::Number) -> String {
    match value {
        ::aws_smithy_types::Number::PosInt(number) => number.to_string(),
        ::aws_smithy_types::Number::NegInt(number) => number.to_string(),
        ::aws_smithy_types::Number::Float(number) => number.to_string(),
    }
}
