// SPDX-License-Identifier: CC0-1.0

//! The `@pattern` a target's PATH PARAMETER values have to satisfy, applied.
//!
//! RULE: a constraint an element shape of a target's collection member declares is enforced
//! where the member is WRITTEN, and reported at the member the collection sat at over that
//! shape's whole declared set — the rule this service already states for every collection the
//! validating walk does reach (`crate::service::collection_element_refusals`), stated here
//! for the one it does not.
//!
//! Two gaps of that walk meet at this member. It reports a constraint of a NESTED structure's
//! member nowhere, because a member schema carries its own name and type rather than the
//! members of the shape it targets, and the expression this element shape declares is one the
//! engine the walk compiles a `@pattern` with cannot read at all: `PathParameterList`'s member
//! targets `PathParameter`, `@pattern ^(?!\s*$).+$`
//! (`smithy_query(query="shape", shape="PathParameterList,PathParameter")`), and an expression
//! carrying look-around is treated as satisfied there
//! (`service_common::unapplied_patterns`, which owns the engine that does read one). So a
//! value that is empty or all whitespace — the one class that expression excludes — would
//! otherwise be stored as a path parameter no invocation could fill a wildcard with.

use crate::ops::types::Target;

/// `PathParameter`'s own expression, as the model declares it
/// (`smithy_query(query="shape", shape="PathParameter")`): a value that is empty, or made of
/// whitespace alone, cannot match it.
///
/// `pub(crate)` because the same text is the one this service PUBLISHES for that shape, which
/// [`crate::state::pattern_requirement`] reads off this one home rather than spelling it a
/// second time.
pub(crate) const PATH_PARAMETER_PATTERN: &str = r"^(?!\s*$).+$";


/// The member the path parameter values of a target sit at, BELOW the target that carries
/// them, as a violation path spells it (lowerCamel) — the spelling the framework's constraint
/// walk reports a member of a list element at.
const BELOW_TARGET: &str = "httpParameters.pathParameterValues";

/// The member the targets of a `PutTargets` request sit at, as a violation path spells it.
const TARGETS_MEMBER: &str = "targets";

/// Why one path parameter value of the target at `index` of the request is not one its
/// element shape admits, or `None` when every value it carries is admissible — or when the
/// target names no path parameters at all.
///
/// `index` is the target's 0-based position in the request's `Targets` list, which the member
/// path a clause is stated at reports as its 1-based one.
///
/// The values are matched the way every request of this tree is held to a `@pattern`
/// (`service_common::unapplied_patterns::modelled_pattern_admits`), so a value is judged by
/// the same engine the boundary validator would have judged it with had it compiled the
/// expression at all.
#[must_use]
pub fn element_violation(index: usize, target: &Target) -> Option<String> {
    let values = target
        .http_parameters
        .as_ref()
        .and_then(|parameters| parameters.path_parameter_values.as_ref())?;
    values
        .iter()
        .any(|value| {
            !::service_common::unapplied_patterns::modelled_pattern_admits(
                PATH_PARAMETER_PATTERN,
                value,
            )
        })
        .then(|| element_refusal(index, values))
}

/// The refusal a path parameter list holding an inadmissible value earns: the clause stated
/// at that member of the target at `index`, quoting the list the request carried and listing
/// the element shape's whole declared set.
///
/// Worded through this service's own refusal wording — the clause
/// ([`crate::state::constraint_clause`]), the counted envelope
/// ([`crate::state::validation_envelope`]) and the expression as this service publishes it
/// ([`crate::state::pattern_requirement`]) — inside the shared nesting sentence for an
/// element set (`service_common::validation_message::element_set_requirement`), so a clause
/// stated here and one the walk's own refusal states about a collection read alike.
///
/// The list is quoted WHOLE, as the shared rendering of a list-valued member renders one
/// (`service_common::validation::rendered_list`): its rendering is no longer than the request
/// that carried it, so quoting it cannot size a message past what the caller sent.
fn element_refusal(index: usize, values: &[String]) -> String {
    let elements: Vec<&str> = values.iter().map(String::as_str).collect();
    let quoted = ::service_common::validation::rendered_list(&elements);
    let requirement = ::service_common::validation_message::element_set_requirement(&[
        crate::state::pattern_requirement(PATH_PARAMETER_PATTERN),
    ]);
    let clause = crate::state::constraint_clause(
        &::service_common::validation::element_member_path(TARGETS_MEMBER, index, BELOW_TARGET),
        Some(&quoted),
        &requirement,
    );
    crate::state::validation_envelope(&[clause])
}
