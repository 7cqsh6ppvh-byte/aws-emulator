// SPDX-License-Identifier: CC0-1.0

//! How this service resolves the resource a request's path names, and what it answers when
//! that name resolves to nothing.
//!
//! RULE: an operation that addresses a stored resource looks the name(s) its path carries
//! up in this service's store, and a name that resolves to nothing is the modelled
//! `NotFoundException` (HTTP 404, doc "The resource you attempted to access doesn't
//! exist.";
//! `smithy_query(query="shape",shape="NotFoundException",model_path="services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/smithy-model/com-amazonaws-pinpointsmsvoice-pinpointsmsvoice.json")`)
//! worded for the STEP of the address that could not be resolved — so the status, the code
//! and the sentence are the same whichever operation asked. This module is the single home
//! of that step, so two operations cannot answer "this name resolves to nothing" in two
//! ways, exactly as [`super::refusal_wording`] is the single home of the bad-request
//! sentences and [`super::authorization`] of the one entitlement question.
//!
//! A configuration set is addressed WITHIN A REGION: the name a path carries identifies a
//! set of the region the request was signed for (`crate::state::request_region`), so every
//! function here takes that region and a name stored in another region resolves to nothing
//! exactly as an unknown name does. That is the same scope the uniqueness rule of
//! `ops::create_configuration_set` enforces, so one name can name one set per region and
//! no request reaches the set of a region it was not signed for.
//!
//! An event destination is addressed in TWO steps — the configuration set that owns it,
//! then the destination inside that set — so each step has its own sentence and the FIRST
//! one that fails is what the request is answered with: a request naming neither an
//! existing set nor an existing destination is told about the set, because that is the step
//! that could not be taken.
//!
//! What differs between the handlers is only HOW each one reaches the record it resolved —
//! a read, a mutable borrow, or a removal — so one function per form is stated here and
//! each returns the one payload. A handler wraps that payload in its own operation's
//! `NotFoundException` variant, the way it already wraps [`super::authorization`]'s one
//! refusal; nothing here names an operation or one of their error enums.
//!
//! ORDERING: resolution comes AFTER both halves of a request a caller can be told to fix —
//! a parameter this service cannot use ([`super::refusal_wording`], 400) and the
//! entitlement decision ([`super::authorization`], 403) — so a caller that may not touch
//! the resource learns nothing about whether its name exists.
//!
//! Not a modelled shape, so this module carries no `_types` suffix and is NOT
//! glob-re-exported: a caller names the module
//! (`types::resource_resolution::configuration_set_mut`), which keeps the origin of the
//! refusal visible at the call site.

use super::NotFoundException;
use crate::state::{
    ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState, ConfigurationSet, EventDestinationRecord,
};

/// The payload for the first step of an address: no configuration set of this service's
/// store carries `configuration_set_name`.
///
/// The name comes FROM THE REQUEST; the rest of the sentence is fixed, so every operation
/// that resolves a configuration set words this one failure identically.
pub fn no_such_configuration_set(configuration_set_name: &str) -> NotFoundException {
    NotFoundException {
        message: Some(format!(
            "configuration set {configuration_set_name} does not exist"
        )),
    }
}

/// The payload for the second step of an address: the configuration set named exists, and
/// carries no event destination named `event_destination_name`.
///
/// Both names come FROM THE REQUEST, and the sentence names the set as well as the
/// destination because a destination name identifies nothing on its own: the same name in
/// another set is another destination.
pub fn no_such_event_destination(
    configuration_set_name: &str,
    event_destination_name: &str,
) -> NotFoundException {
    NotFoundException {
        message: Some(format!(
            "event destination {event_destination_name} does not exist in configuration set \
             {configuration_set_name}"
        )),
    }
}

/// The configuration set `region` holds under `configuration_set_name`, for a handler that
/// only REPORTS it, or [`no_such_configuration_set`] when that region holds no such set.
pub fn configuration_set<'store>(
    store: &'store ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState,
    region: &str,
    configuration_set_name: &str,
) -> Result<&'store ConfigurationSet, NotFoundException> {
    store
        .region(region)
        .configuration_sets
        .get(configuration_set_name)
        .ok_or_else(|| no_such_configuration_set(configuration_set_name))
}

/// The configuration set `region` holds under `configuration_set_name`, for a handler that
/// is about to CHANGE it or something inside it, or [`no_such_configuration_set`] when that
/// region holds no such set.
pub fn configuration_set_mut<'store>(
    store: &'store mut ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState,
    region: &str,
    configuration_set_name: &str,
) -> Result<&'store mut ConfigurationSet, NotFoundException> {
    store
        .region_mut(region)
        .and_then(|partition| partition.configuration_sets.get_mut(configuration_set_name))
        .ok_or_else(|| no_such_configuration_set(configuration_set_name))
}

/// Take the configuration set `region` holds under `configuration_set_name` out of the
/// store, or answer [`no_such_configuration_set`] when that region has none to take — so a
/// delete is not idempotent here: a second delete of the same name resolves to nothing like
/// any other unknown name.
///
/// The set owns its event destinations, so they go with it and nothing is left behind for a
/// later create of the same name to inherit.
pub fn remove_configuration_set(
    store: &mut ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState,
    region: &str,
    configuration_set_name: &str,
) -> Result<ConfigurationSet, NotFoundException> {
    store
        .remove_configuration_set(region, configuration_set_name)
        .ok_or_else(|| no_such_configuration_set(configuration_set_name))
}

/// The stored event destination the two-step address names in `region`, for a handler that
/// is about to change it — or the payload of whichever step could not be resolved.
pub fn event_destination_mut<'store>(
    store: &'store mut ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState,
    region: &str,
    configuration_set_name: &str,
    event_destination_name: &str,
) -> Result<&'store mut EventDestinationRecord, NotFoundException> {
    configuration_set_mut(store, region, configuration_set_name)?
        .event_destinations
        .get_mut(event_destination_name)
        .ok_or_else(|| no_such_event_destination(configuration_set_name, event_destination_name))
}

/// Take the event destination the two-step address names in `region` out of the set that
/// owns it, or answer the payload of whichever step could not be resolved — including a
/// destination that is already gone, which is why a second delete of one name is the same
/// 404 an unknown name gets.
pub fn remove_event_destination(
    store: &mut ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState,
    region: &str,
    configuration_set_name: &str,
    event_destination_name: &str,
) -> Result<EventDestinationRecord, NotFoundException> {
    configuration_set_mut(store, region, configuration_set_name)?
        .event_destinations
        .remove(event_destination_name)
        .ok_or_else(|| no_such_event_destination(configuration_set_name, event_destination_name))
}
