// SPDX-License-Identifier: CC0-1.0

//! Where the capability elements this front door publishes on a catalogue record come from —
//! and why not from here.
//!
//! A record of this door's engine-version and orderable-option catalogues carries capability
//! elements no view's model declares a member for, so no handler of this crate can write one:
//! a generated shape is validated against its model shape member for member. They are written
//! at the one seam a response of this door is rendered through, in the crate the three views
//! of this door share — `service_common::rds_front_door_catalog_elements`, whose module
//! documentation states the rule and the published scope of every element — and this service
//! serves every operation behind it from its audited routing table (see
//! [`super::management_events`]). The wrapper is re-exported here so the service module names
//! that seam once.

pub use ::service_common::rds_front_door_catalog_elements::CatalogElementsOperation;
