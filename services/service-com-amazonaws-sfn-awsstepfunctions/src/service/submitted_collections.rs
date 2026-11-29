// SPDX-License-Identifier: CC0-1.0

//! The COLLECTION half of the value a constraint clause of this service quotes: what the
//! framework's walk states for a collection member, and what AWS states there instead.
//!
//! A `@length` on a list is checked ON THE MEMBER, before the validating walk descends
//! into its elements, so the only rendering the framework has for the rejected value there
//! is a SUMMARY of its size (`<n> items`) — text no caller sent. AWS quotes the value the
//! clause is about there too, rendered the way a list renders: `[<element>, …]`, each
//! structure element as `<ShapeName>(<member>=<value>, …)`.
//!
//! The restoring rule itself is the tree's shared one
//! ([`::service_common::validation_message::quoting_the_submitted_collection`]); what is
//! this service's own, and so what lives here, is the MODEL fact it needs — which
//! collection this model bounds, and therefore how many member positions the collecting
//! walk has to visit before such a clause can quote one. The layer that holds the request
//! and applies it is [`super::submitted_values`].
//!
//! The one case that needs no request at all is the EMPTY collection, which the walk's
//! `0 items` summary determines completely; [`super::validation`] already answers that
//! through the shared rule for it, so nothing here repeats it.

use ::service_common::validation::SubmittedEcho;
use ::smithy_server_runtime::Violation;

/// The member POSITIONS the echo-collecting walk may visit for one request of this
/// service, stated from this model rather than left to the shared default.
///
/// A collection is quoted in a clause only when every one of its elements was walked, and
/// the one bounded collection of STRUCTURES this model declares is
/// `RoutingConfigurationList` (`@length` max 2 over the two-member
/// `RoutingConfigurationListItem`:
/// `smithy_query(query="shape", shape="RoutingConfigurationList")`), so the refusal of a
/// three-element list needs about a dozen positions. The ceiling is well past that so a
/// caller that sends many more entries than the bound admits is still quoted; past it the
/// framework's own count summary stands, which is the fail-safe direction.
pub(super) const MAX_ECHO_POSITIONS: usize = 1024;

/// `violation` with the value half of a clause about a COLLECTION member restored to the
/// collection the request carried, where the framework's walk stored its own summary of
/// its size.
///
/// A thin naming of the shared rule, so the one place this service applies it reads the
/// same way as the whole-value rule beside it; every decision about WHICH clause is
/// touched is that rule's.
pub(super) fn quoting_the_collection(violation: Violation, echo: &SubmittedEcho) -> Violation {
    ::service_common::validation_message::quoting_the_submitted_collection(
        violation,
        echo.clone(),
    )
}
