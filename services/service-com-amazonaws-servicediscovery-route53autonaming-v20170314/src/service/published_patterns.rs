// SPDX-License-Identifier: CC0-1.0

//! The EXPRESSION a constraint refusal of this service quotes for a member whose value is
//! outside its modelled `@pattern`.
//!
//! # The rule
//!
//! A `@pattern` clause states the expression the service PUBLISHES for the member's shape,
//! which is not always the shape's trait text: a Smithy `@pattern` is a find, so a model
//! writes a `^` / `$` pair around an expression to make the match total, and where the
//! expression it wrapped already pinned a value itself — it carries an anchor of its own —
//! that pair is the model's wrapping rather than part of the grammar a caller reads out of
//! the message. Such a clause quotes what the pair encloses; a shape whose expression carries
//! no anchor of its own is published with the pair and quoted as the model declares it.
//!
//! Which form a shape takes is read off its OWN expression, so no member and no shape is
//! listed here and nothing has to be added when the model gains one. For this model the rule
//! separates the service name — whose expression bounds its own length with an anchored
//! look-ahead and anchors its dotted-label branches, and which this service therefore quotes
//! without the pair — from the namespace names and the instance attribute keys and values,
//! whose expressions anchor nothing themselves and are quoted exactly as declared.
//!
//! The rule itself, the reading of an anchor and the drop are the tree's shared ones
//! ([`::service_common::validation::unanchored_wrapping_an_anchored_expression`], the home
//! for the renderings of a published expression); what is this service's own is only that it
//! states this one. REPORTED, not ENFORCED: the constraint walk keeps applying each model
//! trait as written, so which values this service admits does not change here.

use ::service_common::validation::unanchored_wrapping_an_anchored_expression;
use ::smithy_server_runtime::{Violation, ViolationKind};

/// `violation` with a `@pattern` requirement stating the expression this service publishes
/// for the member's shape, and any other violation kind unchanged.
///
/// The clause around it stays the framework's — the member path, the echoed value and the
/// requirement's wording all keep coming from the one place that writes them; only the
/// expression inside the requirement is restated.
pub(super) fn as_published(violation: &Violation) -> Violation {
    let ViolationKind::Pattern(declared) = &violation.kind else {
        return violation.clone();
    };
    Violation {
        path: violation.path.clone(),
        kind: ViolationKind::Pattern(unanchored_wrapping_an_anchored_expression(declared)),
        value: violation.value.clone(),
        sensitive: violation.sensitive,
    }
}
