// SPDX-License-Identifier: CC0-1.0

//! Which of an integration's MAPPING MAPS its stored configuration carries whether or not
//! they hold an entry.
//!
//! `Integration$RequestParameters`, `Integration$RequestTemplates` and
//! `Integration$ResponseParameters` are neither `@required` nor given a `@default` by the
//! model, so WHICH of them an integration reports is part of that integration's own stored
//! configuration rather than something read off a map's size: a write that STATES a map
//! configures that mapping — the empty map it stated included, which is how a caller clears
//! one — while a map no write ever stated is not part of the configuration at all and the
//! integration reports no such member. An absent member and an empty one are different facts
//! to a client that tests a member's presence to decide whether a mapping was configured.
//!
//! The same reading a route gives its own collection members
//! ([`crate::state::MaterializedRouteCollections`]); each is applied in the one projection
//! every reader of that resource goes through ([`crate::state::Integration::to_wire`]), so a
//! create, the readers, the listing and the patch all report one integration the same way.

/// The mapping maps of one integration that its stored configuration materialized. Every
/// field is `false` for an integration no write stated that map on, which is the record a
/// create carrying none of them produces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MaterializedIntegrationMaps {
    /// `Integration$RequestParameters`.
    pub request_parameters: bool,
    /// `Integration$RequestTemplates`.
    pub request_templates: bool,
    /// `Integration$ResponseParameters`.
    pub response_parameters: bool,
}
