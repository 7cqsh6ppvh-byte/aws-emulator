// SPDX-License-Identifier: CC0-1.0

//! How this service NAMES, in the `x-amzn-errortype` response header, the error shape a
//! failure is answered with — which namespace qualifies which shape, and nothing else.
//!
//! RULE: a `restJson1` client resolves a failure's error shape from that header, and the
//! framework's renderers write the shape's bare name into it. What this service's wire
//! carries is the QUALIFIED form — the shape name, a `:`, then the LOCATOR of the namespace
//! that DECLARES the shape, under the service stack's locator root:
//!
//! ```text
//! HTTP/1.1 404 Not Found
//! x-amzn-errortype: ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.percdataplane/
//!
//! {"__type":"ResourceNotFoundException","message":"The managed resource was not found."}
//! ```
//!
//! The locator is not part of the shape's NAME — every SDK resolves the shape from the text
//! before the separator (and after a `#`), so nothing a client resolves changes — but it is
//! what this service's wire carries, and a client that reads, logs or validates the whole
//! header value sees it.
//!
//! WHICH namespace qualifies a shape follows from WHICH LAYER declares it, which is the one
//! fact this module holds: the shapes of this service's own model under [`SHAPE_NAMESPACE`],
//! and the access denial — which ARC answers from the layer in FRONT of its operations, in
//! that layer's envelope rather than in the operation's (see [`super::denial_envelope`]) —
//! under that layer's own [`DENIAL_NAMESPACE`]. Neither namespace is the one this crate's
//! Smithy model carries (`com.amazonaws.arczonalshift#PercDataPlane`,
//! `smithy_query(query="service_info")`), so there is nothing in the model to read either
//! off; both are stated, as this service's recorded refusals name them.
//!
//! The form itself, and the reader that takes a shape back out of a header value whatever
//! form it arrived in, are [`::service_common::error_type_locator`]'s — the one place in the
//! tree that owns where a rendered failure names its shape. What is here is the per-shape
//! CHOICE of namespace, which the shared wrappers (one locator for a whole service) cannot
//! make. WHERE the choice is applied to an answer is [`super::served_protocol`]'s.

use ::service_common::error_type_locator::{header_shape_named, namespace_locator};

use super::denial_envelope::ACCESS_DENIAL;

/// The namespace that declares this service's OWN shapes on the wire — what the qualified
/// `x-amzn-errortype` value of a failure its operations answer names.
pub const SHAPE_NAMESPACE: &str = "com.amazon.percdataplane";

/// The namespace that declares the error class ARC answers from the layer in FRONT of its
/// operations: the service stack's own, which is where that layer's shapes live rather than
/// in any one service's model (see [`super::denial_envelope`] for the rest of what that
/// layer decides about a denial).
pub const DENIAL_NAMESPACE: &str = "com.amazon.coral.service";

/// The locator each error shape this service answers is qualified with, built once because
/// every failure is qualified on the way out.
#[derive(Debug)]
pub(super) struct ShapeLocators {
    /// The locator the shapes of this service's own model take.
    own: String,
    /// The locator the class answered by the layer in front of the operations takes.
    denial: String,
}

impl ShapeLocators {
    /// The two locators this service qualifies with, each from the namespace that declares
    /// the shapes it covers.
    pub(super) fn new() -> Self {
        Self {
            own: namespace_locator(SHAPE_NAMESPACE),
            denial: namespace_locator(DENIAL_NAMESPACE),
        }
    }

    /// The locator the shape `error_code` names is qualified with: the layer that declares
    /// it decides, so the class answered in front of the operations takes that layer's
    /// namespace and every shape of this service's model takes its own.
    ///
    /// `error_code` is matched by the SHAPE it names, so a value spelled with its namespace
    /// or already carrying a locator picks the same one.
    pub(super) fn for_shape(&self, error_code: &str) -> &str {
        if ACCESS_DENIAL.contains(&header_shape_named(error_code)) {
            &self.denial
        } else {
            &self.own
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ShapeLocators, DENIAL_NAMESPACE, SHAPE_NAMESPACE};
    use ::service_common::error_type_locator::namespace_locator;

    /// RULE: the locator a shape is qualified with is the one of the namespace that DECLARES
    /// it — this service's own shapes under its wire namespace, the class answered in front
    /// of its operations under that layer's.
    ///
    /// The rows differ along what the rule generalises over: which layer declares the class,
    /// and the FORM the renderer named the shape in (bare, spelled with its namespace,
    /// already carrying a locator).
    #[test]
    fn a_shape_is_qualified_under_the_namespace_that_declares_it() {
        let locators = ShapeLocators::new();
        let own = namespace_locator(SHAPE_NAMESPACE);
        let denial = namespace_locator(DENIAL_NAMESPACE);
        let already_qualified = format!("ResourceNotFoundException{own}");
        // (case, the code the renderer named, the locator it takes)
        let rows: Vec<(&str, &str, &String)> = vec![
            ("a shape of this service's model", "ResourceNotFoundException", &own),
            ("another shape of this service's model", "ConflictException", &own),
            ("a server fault of this service's model", "InternalServerException", &own),
            ("a refusal of this service's model", "ValidationException", &own),
            (
                "the class answered in front of the operations",
                "AccessDeniedException",
                &denial,
            ),
            (
                "a shape the renderer spelled with its namespace",
                "com.amazonaws.arczonalshift#ValidationException",
                &own,
            ),
            (
                "a denial the renderer spelled with its namespace",
                "com.amazonaws.arczonalshift#AccessDeniedException",
                &denial,
            ),
            (
                "a shape already carrying its locator",
                &already_qualified,
                &own,
            ),
        ];

        for (case, code, expected) in rows {
            let chosen = locators.for_shape(code);
            assert_eq!(
                chosen,
                expected.as_str(),
                "case {case:?}: expected the locator {expected:?}, got {chosen:?}"
            );
        }
    }
}
