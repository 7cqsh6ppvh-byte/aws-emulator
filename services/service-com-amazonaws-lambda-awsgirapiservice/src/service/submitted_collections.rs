// SPDX-License-Identifier: CC0-1.0

//! The COLLECTION half of the value a constraint clause of this service quotes: the LIST the
//! request carried at the member a clause names, where the framework's walk holds only a
//! summary of that list's size.
//!
//! A `@length` on a list is checked ON THE MEMBER, before the validating walk descends into
//! its elements, so the rendering the framework stores for the rejected value there is a
//! SUMMARY of its size (`<n> items`) — text no caller sent. A clause of this service quotes
//! the value the member held there too: the list as a list renders, `[<element>, …]`, with a
//! structure element written the way this service writes a modelled structure inside a
//! message — the shape's name over EVERY member the shape declares, in declaration order,
//! one the request left unset as `null`
//! (`<ShapeName>(<member>=<value>, …)`, the form
//! [`crate::state::event_invoke_config`]'s destination-config refusal is recorded carrying).
//!
//! WHY a layer of this service rather than the shared restorer: the shared walk rebuilds a
//! quoted list out of the SCALAR leaves it recorded (`service_common::validation`), so a
//! list of scalars already reaches a clause quoted — `architectures` is pinned that way in
//! `tests/all/collection_element_refusals.rs` — while a list whose elements are STRUCTURES
//! has no scalar leaf at the list's own position and keeps the summary, which the renderer
//! then states with no value at all. This is the seam that renders those elements, through
//! the tree's own composite renderer, so one rule covers a list whatever its elements are.
//!
//! Only that one clause is touched, and only where the request is at hand: the refusal path
//! handed the violations ALONE ([`crate::service::stated_request_refusal`]) states no
//! collection, exactly as before.

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::service_common::validation::SubmittedEcho;
use ::smithy_server_runtime::{Operation, ServerHttpProtocol, Violation, ViolationKind};

/// The member POSITIONS the echo-collecting walk may visit for one request of this service,
/// stated from this model rather than left to the shared default.
///
/// A collection is quoted only when every one of its elements was walked, and the bounded
/// collections of STRUCTURES this model declares are small — `FileSystemConfigList` is
/// `@length(max: 1)` over the three-member `FileSystemConfig`
/// (`smithy_query(query="shape", shape="FileSystemConfigList,FileSystemConfig")`), and the
/// event-source filter and access-configuration lists are of the same order — so a refusal of
/// a list many times past its bound needs a few dozen positions. The ceiling is well past
/// that, and is a MODEL constant rather than a request-sized one; past it the framework's own
/// count summary stands, which is the fail-safe direction.
const MAX_ECHO_POSITIONS: usize = 1024;

/// `violations` with the value half of every clause about a LIST member restored to the list
/// `req` carried, where the validating walk stored its own summary of that list's size.
///
/// The request is re-read only when such a clause is in the refusal at all, so a request
/// refused by nothing else pays for no second walk. Every bound on what one clause may quote
/// is the shared walk's.
pub(super) fn quoting_the_submitted_lists<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
    violations: Vec<Violation>,
) -> Vec<Violation> {
    if !violations.iter().any(summarises_a_list) {
        return violations;
    }
    let rendered: ::std::collections::HashMap<String, String> =
        ::service_common::validation::refusing_violations_with_declared_echoes_over::<O>(
            protocol,
            req,
            MAX_ECHO_POSITIONS,
        )
        .into_iter()
        .filter_map(|(violation, echo)| match echo {
            SubmittedEcho::Rendered(value) => Some((violation.path, value)),
            SubmittedEcho::Absent | SubmittedEcho::Unrendered => None,
        })
        .collect();
    violations
        .into_iter()
        .map(|violation| match rendered.get(&violation.path) {
            Some(quoted) if summarises_a_list(&violation) => {
                ::service_common::validation_message::quoting_the_submitted_collection(
                    violation,
                    SubmittedEcho::Rendered(quoted.clone()),
                )
            }
            _ => violation,
        })
        .collect()
}

/// Whether `violation` is a clause about a LIST whose stored value is the walk's own summary
/// of its size — the one clause this module restores, read through the shared reading of that
/// summary (`service_common::validation_message::list_item_count`).
///
/// A clause already carrying the caller's own bytes is not one, and neither is a MAP's: the
/// walk summarises one as `<n> entries`, and how this service states a map is
/// [`crate::service::validation`]'s.
fn summarises_a_list(violation: &Violation) -> bool {
    matches!(
        violation.kind,
        ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
    ) && violation.value.as_deref().is_some_and(|stored| {
        ::service_common::validation_message::list_item_count(stored).is_some()
    })
}
