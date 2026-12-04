// SPDX-License-Identifier: CC0-1.0

//! How a configuration bundle's component configuration documents are STORED.
//!
//! `ComponentConfiguration$configuration` is "the configuration values as a
//! flexible JSON document" (`smithy_query doc shape=ComponentConfiguration
//! member=configuration`), targeting the Smithy `document` type. A document
//! carries the caller's own JSON value tree: its structure AND the type of every
//! leaf — a number stays a JSON number, a boolean stays a JSON literal, a string
//! stays a string — because the document type defines no conversion between
//! them. So a write stores the document it was handed verbatim, and every read
//! reports it unchanged: the bundle is a store of the caller's configuration, not
//! a renderer of it.
//!
//! The one thing a write does normalise is the ORDER of the component map
//! ([`stored_components`]): the request's map arrives unordered, and the store
//! keeps it as a `BTreeMap` so repeated reads of one version report its
//! components in one order. The documents inside it are moved, never walked, so
//! no caller-chosen nesting drives recursion here.

use std::collections::BTreeMap;

use crate::ops::types::ComponentConfiguration;

/// The components a write of a bundle stores, from the map the request carried:
/// the caller's component identifiers as the keys the store orders its map by,
/// each configuration document exactly as it arrived.
pub fn stored_components(
    submitted: impl IntoIterator<Item = (String, ComponentConfiguration)>,
) -> BTreeMap<String, ComponentConfiguration> {
    submitted.into_iter().collect()
}
