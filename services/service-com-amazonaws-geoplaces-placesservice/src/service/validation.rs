// SPDX-License-Identifier: CC0-1.0

//! How this service states a request the framework refused before any handler ran.
//!
//! geo-places models `ValidationException` with THREE members —  `Message`,
//! `Reason` and `FieldList`, the last two `@required`
//! (`smithy_query(query="shape",shape="ValidationException")`) — so no refusal it
//! serves may carry fewer. The framework's pre-dispatch renderer gets the status
//! and the error code right, but writes the prose into a framework-chosen
//! lowercase `message` key and nothing else, because
//! [`smithy_server_runtime::Refused`] is a code and a message: it cannot carry
//! `reason` or `fieldList` at all.
//!
//! [`ModelledValidation`] closes that gap. Every modelled operation is served
//! through it, and a request it finds refusable is answered in the modelled
//! `ValidationException` instead. The violations come from the tree's shared
//! collector (`service_common::validation::refusing_violations`, which drives the
//! protocol's own deserializer and `constraints::validate` over the built input),
//! so this front cannot refuse a different set of requests than the walk behind it
//! — only state them in the modelled shape.

use std::marker::PhantomData;

use service_common::validation::refusing_violations;
use smithy_server_runtime::{BoxFuture, ErasedOperation, Operation, Service, Violation};

use crate::ops::types::{ValidationException, ValidationExceptionField};

/// The HTTP status a `ValidationException` carries: the `@httpError 400` the model
/// declares on it, restated here because this front serializes the error itself
/// rather than returning it through an operation's error channel.
const VALIDATION_STATUS: u16 = 400;

/// The enum shape a request member targets, by operation and by the member's
/// model spelling — what an "enumerated value" refusal names.
///
/// A runtime member schema carries the member's own shape id and its constraint
/// traits, not the id of the shape it targets, so the mapping cannot be read off
/// `INPUT_SCHEMA`. It is the model's, taken from
/// `smithy_query(query="operation",operation="<op>")` for every request member
/// whose target is an enum (directly, or as the element of a list of enums), with
/// the filter members from
/// `smithy_query(query="shape",shape="<Op>Filter")`. Each target names a
/// `*_VALUES` constant in `crate::ops::types`, which is the generated statement of
/// that same enum.
///
/// `None` for a member no enum backs, in which case the refusal keeps the generic
/// constraint sentence rather than naming a shape the model does not have.
pub fn enumerated_shape(operation: &str, member: &str) -> Option<&'static str> {
    let table: &[(&str, &str)] = match operation {
        "Autocomplete" => &[
            ("IntendedUse", "AutocompleteIntendedUse"),
            ("PostalCodeMode", "PostalCodeMode"),
            ("AdditionalFeatures", "AutocompleteAdditionalFeature"),
            ("Filter.IncludePlaceTypes", "AutocompleteFilterPlaceType"),
        ],
        "Geocode" => &[
            ("IntendedUse", "GeocodeIntendedUse"),
            ("PostalCodeMode", "PostalCodeMode"),
            ("AddressNamesMode", "GeocodeAddressNamesMode"),
            ("AdditionalFeatures", "GeocodeAdditionalFeature"),
            ("AddressTranslations", "AddressTranslationComponent"),
            ("Filter.IncludePlaceTypes", "GeocodeFilterPlaceType"),
        ],
        "GetPlace" => &[
            ("IntendedUse", "GetPlaceIntendedUse"),
            ("AddressNamesMode", "GetPlaceAddressNamesMode"),
            ("AdditionalFeatures", "GetPlaceAdditionalFeature"),
        ],
        "ReverseGeocode" => &[
            ("IntendedUse", "ReverseGeocodeIntendedUse"),
            ("AddressNamesMode", "ReverseGeocodeAddressNamesMode"),
            ("AdditionalFeatures", "ReverseGeocodeAdditionalFeature"),
            ("Filter.IncludePlaceTypes", "ReverseGeocodeFilterPlaceType"),
        ],
        "SearchNearby" => &[
            ("IntendedUse", "SearchNearbyIntendedUse"),
            ("AdditionalFeatures", "SearchNearbyAdditionalFeature"),
        ],
        "SearchText" => &[
            ("IntendedUse", "SearchTextIntendedUse"),
            ("TravelMode", "SearchTextTravelMode"),
            ("AdditionalFeatures", "SearchTextAdditionalFeature"),
        ],
        "Suggest" => &[
            ("IntendedUse", "SuggestIntendedUse"),
            ("TravelMode", "SuggestTravelMode"),
            ("AdditionalFeatures", "SuggestAdditionalFeature"),
        ],
        _ => &[],
    };
    table
        .iter()
        .find(|(name, _)| *name == member)
        .map(|(_, enumeration)| *enumeration)
}

/// The modelled `ValidationException` for the constraints the framework found
/// `operation`'s request violated.
///
/// Every violation contributes one `FieldList` entry naming the request element
/// at fault — [`crate::state::field_path`], so a constraint broken by one
/// element of a list names that element by its position — and stating its own
/// rule, and the top-level `Message` states them all: a caller fixing its
/// request needs each element named, and the two members the model marks
/// `@required` are therefore always populated.
///
/// The enum shape a member targets is keyed by the member's own name
/// ([`crate::state::member_of_path`]), which is the model's spelling and carries
/// no element position: every element of one list targets the same shape.
///
/// The `Reason` is each violation's own ([`crate::state::violation_reason`]) while
/// they agree, and the field-validation one as soon as they do not: a request that
/// both left a member out and broke a declared bound has broken a field's rule.
///
/// `None` when there is nothing to state, so the generated walk answers instead.
pub fn boundary_exception(
    operation: &str,
    violations: &[Violation],
) -> Option<ValidationException> {
    if violations.is_empty() {
        return None;
    }
    let field_list: Vec<ValidationExceptionField> = violations
        .iter()
        .map(|violation| ValidationExceptionField {
            name: crate::state::field_path(&violation.path),
            message: crate::state::violation_message(
                violation,
                enumerated_shape(
                    operation,
                    &crate::state::member_of_path(&violation.path),
                ),
            ),
        })
        .collect();
    let message = field_list
        .iter()
        .map(|field| field.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let reason = violations
        .iter()
        .map(crate::state::violation_reason)
        .reduce(|held, next| {
            if held == next {
                held
            } else {
                crate::state::REASON_FIELD_VALIDATION_FAILED
            }
        })?;
    Some(ValidationException {
        message,
        reason: reason.to_string(),
        field_list,
    })
}

/// Serves `O` through the modelled `ValidationException` when the request breaks a
/// modelled constraint, and hands every other request to the generated walk.
///
/// Generic over the OPERATION, not over this service: the input shape to read and
/// the schema to validate against are the operation's own, read off its
/// `impl Operation` (`O::INPUT_SCHEMA`, `O::NAME`) rather than spelled out here,
/// so this front validates exactly what the generated walk would and cannot drift
/// from the model. One instance per operation lives in
/// `EmulatedService::validation_front`.
pub(crate) struct ModelledValidation<O>(pub(crate) PhantomData<O>);

impl<O: Operation> ErasedOperation for ModelledValidation<O> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r aws_smithy_runtime_api::http::Request,
        ctx: &'r smithy_server_runtime::OperationContext<'r>,
    ) -> BoxFuture<'r, aws_smithy_runtime_api::http::Response> {
        Box::pin(async move {
            let protocol = svc.definition().wire_protocol(req).protocol();
            // Both refusal classes — a `@required` member absent, found while
            // READING the request, and a value outside a declared constraint,
            // found while walking the one that was read — come from the shared
            // collector, so this front cannot find a different set from the walk
            // behind it. It is empty for a failure that is not a refusal (a body
            // the codec cannot read at all), which that walk answers itself.
            let violations = refusing_violations::<O>(protocol, req);
            if let Some(exception) = boundary_exception(O::NAME, &violations) {
                return protocol
                    .serialize_error(
                        &exception,
                        &crate::ops::types::SCHEMA_VALIDATION_EXCEPTION,
                        ValidationException::shape_name(),
                        VALIDATION_STATUS,
                    )
                    .unwrap_or_else(|e| svc.definition().framework_error_response(e, req));
            }
            // Nothing this front states: run the generated deserialize -> validate
            // -> handle -> serialize walk, which also renders a refusal this front
            // declined through `override_refusal`. Reached through the routing
            // table rather than through `override_operation`, which would route
            // straight back here. The walk reads and validates the body again —
            // the price of answering a refusal in the modelled shape, paid once
            // per request on a body the transport has already bounded.
            match svc.definition().routing_table().get(O::NAME) {
                Some(op) => op.run(svc, req, ctx).await,
                None => svc.definition().routing_error_response(req),
            }
        })
    }
}
