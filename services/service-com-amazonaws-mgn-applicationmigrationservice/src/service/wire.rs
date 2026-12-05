// SPDX-License-Identifier: CC0-1.0

//! How a failure of this service names its error SHAPE on the wire.
//!
//! # The rule
//!
//! Application Migration Service names the error shape of a failure TWICE, in two forms:
//!
//! * the `x-amzn-errortype` response header carries the shape's bare NAME, which is what a
//!   `restJson1` client resolves the shape from;
//! * the body's `__type` discriminator carries a FULLY QUALIFIED shape id — the shape's name
//!   under the namespace this service's own front end declares its shapes in, which is
//!   [`WIRE_NAMESPACE`] and not the namespace its published Smithy model carries.
//!
//! Every recorded failure of this API shows both halves: a refused `InitializeService`
//! answers `x-amzn-errortype: ValidationException` with the body
//! `{"__type": "com.amazon.mgn#ValidationException", "reason": "OTHER", …}`, and a listing
//! asked for an import that does not exist answers the same header form with the body
//! `{"__type": "com.amazon.mgn#ResourceNotFoundException", …}`. The namespace is not part of
//! the shape's name — no SDK reads it as one — but it is what this service's wire carries,
//! and a client that reads the whole value sees it.
//!
//! # Why a service needs this
//!
//! The framework's shared `restJson1` renderer writes ONE value into both places (the error
//! code the operation's error channel resolved, which is the bare shape name), and
//! `vendor/` is read-only, so the two forms are stated at the seam this crate owns over the
//! answers it writes: [`crate::service`]'s `serialize_error`, which every modelled failure
//! of this service passes through.
//!
//! A shape this service's model does NOT declare — the framework's own synthetic shapes,
//! which no model carries — keeps the name it was rendered with: the namespace states where
//! a shape is DECLARED, so qualifying such a name would name a shape that does not exist.

use aws_smithy_runtime_api::http::Response as RtResponse;
use aws_smithy_schema::Schema;

/// The namespace this service's own front end declares its shapes under, which the `__type`
/// of a failure names an error shape of its model in. See the module docs for the recorded
/// bodies it comes from.
const WIRE_NAMESPACE: &str = "com.amazon.mgn";

/// The namespace this service's Smithy model declares its own shapes under
/// (`smithy_query(query="service_info")`: the service shape is
/// `com.amazonaws.mgn#ApplicationMigrationService`).
///
/// It is how an error shape of the MODEL is told apart from one of the framework's synthetic
/// shapes (`smithy.framework#…`, which no model declares): only the former is named in
/// [`WIRE_NAMESPACE`].
const SERVICE_MODEL_NAMESPACE: &str = "com.amazonaws.mgn";

/// The form the BODY of a failure serialized from `error_schema` names its error shape in,
/// given the `error_code` the framework resolved for it (the shape's own name).
///
/// An error shape of this service's model is named by its shape id in [`WIRE_NAMESPACE`];
/// any other shape keeps the name it was rendered with (see the module docs). IDEMPOTENT: a
/// value that already carries a namespace is read back to its name first, so two layers
/// applying this cannot report two namespaces for one failure.
pub(super) fn error_shape_id(error_schema: &Schema, error_code: &str) -> String {
    let name = ::service_common::error_type_locator::shape_named(error_code);
    if error_schema.shape_id().namespace() == SERVICE_MODEL_NAMESPACE {
        format!("{WIRE_NAMESPACE}#{name}")
    } else {
        error_code.to_string()
    }
}

/// State the bare shape NAME in `response`'s error-type header, where the renderer wrote the
/// qualified `rendered` id it was handed.
///
/// The header is the one place a `restJson1` client resolves the shape from, and this
/// service's wire carries the bare name there. Only a header the renderer wrote from
/// `rendered` is restated, so a member the model binds to that header keeps its own value;
/// the insert is FALLIBLE and ignored on failure, because an error path that turned a header
/// into a transport failure would replace a modelled 4xx with a 500 an SDK retries.
pub(super) fn state_the_bare_shape_in_the_header(response: &mut RtResponse, rendered: &str) {
    let header = ::service_common::error_type_locator::ERROR_TYPE_HEADER;
    if response.headers().get(header) != Some(rendered) {
        return;
    }
    let name = ::service_common::error_type_locator::shape_named(rendered);
    if name == rendered {
        return;
    }
    let _ = response.headers_mut().try_insert(header, name.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_schema::{ShapeId, ShapeType};
    use aws_smithy_types::body::SdkBody;

    /// An error shape of this service's model.
    static MODELLED: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.mgn#ResourceNotFoundException",
            "com.amazonaws.mgn",
            "ResourceNotFoundException",
        ),
        ShapeType::Structure,
        &[],
    );

    /// A synthetic shape of the framework, which no model declares.
    static SYNTHETIC: Schema = Schema::new_struct(
        ShapeId::from_static(
            "smithy.framework#NotImplemented",
            "smithy.framework",
            "NotImplemented",
        ),
        ShapeType::Structure,
        &[],
    );

    /// RULE: the body names an error shape of this service's MODEL by its shape id in the
    /// namespace this service's wire declares it under, and every other shape by the name it
    /// was rendered with. The rows differ along what the rule generalises over: which shape
    /// declares the error, and whether the rendered value already carries a namespace.
    #[test]
    fn the_body_names_a_modelled_error_shape_in_the_wire_namespace() {
        // (case, the shape the failure was serialized from, the rendered code, the `__type`)
        let rows: &[(&str, &Schema, &str, &str)] = &[
            (
                "a modelled error shape",
                &MODELLED,
                "ResourceNotFoundException",
                "com.amazon.mgn#ResourceNotFoundException",
            ),
            (
                "another modelled error shape",
                &MODELLED,
                "ValidationException",
                "com.amazon.mgn#ValidationException",
            ),
            (
                "a code that already carries a namespace",
                &MODELLED,
                "com.amazon.mgn#UninitializedAccountException",
                "com.amazon.mgn#UninitializedAccountException",
            ),
            (
                "a shape no model declares",
                &SYNTHETIC,
                "NotImplemented",
                "NotImplemented",
            ),
        ];

        for (case, schema, code, expected) in rows {
            let named = error_shape_id(schema, code);
            assert_eq!(
                named, *expected,
                "case {case:?}: expected the body to name {expected:?}, got {named:?}"
            );
        }
    }

    /// RULE: the error-type header states the bare shape name wherever the renderer wrote
    /// the qualified id, and a header value this rule did not write is left alone.
    #[test]
    fn the_header_states_the_bare_shape_name() {
        let header = ::service_common::error_type_locator::ERROR_TYPE_HEADER;
        // (case, what the renderer wrote in the header, what it was handed, the header after)
        let rows: &[(&str, &str, &str, &str)] = &[
            (
                "a qualified id the renderer wrote",
                "com.amazon.mgn#ResourceNotFoundException",
                "com.amazon.mgn#ResourceNotFoundException",
                "ResourceNotFoundException",
            ),
            (
                "a bare name the renderer wrote",
                "NotImplemented",
                "NotImplemented",
                "NotImplemented",
            ),
            (
                "a header value the renderer did not write from the rendered id",
                "SomeModelBoundValue",
                "com.amazon.mgn#ValidationException",
                "SomeModelBoundValue",
            ),
        ];

        for (case, written, rendered, expected) in rows {
            let mut response = RtResponse::new(
                ::aws_smithy_runtime_api::http::StatusCode::try_from(400u16).expect("400"),
                SdkBody::empty(),
            );
            response
                .headers_mut()
                .try_insert(header, written.to_string())
                .expect("a valid header value");
            state_the_bare_shape_in_the_header(&mut response, rendered);
            assert_eq!(
                response.headers().get(header),
                Some(*expected),
                "case {case:?}: expected the header to name {expected:?}"
            );
        }
    }
}
