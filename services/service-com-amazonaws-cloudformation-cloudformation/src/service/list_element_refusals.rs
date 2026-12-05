// SPDX-License-Identifier: CC0-1.0

//! A constraint a LIST member of a request breaks — its own length, or its ELEMENTS' — stated
//! the way this service states it: at the list member, in the sentence CloudFormation words
//! for it.
//!
//! ## The rules
//!
//! **An element's constraint.** The framework's constraint walk reports such a violation at
//! the ELEMENT it found it on —
//! `'<list>.<1-based position>.member'`, quoting that one element — because that is where the
//! value is. CloudFormation reports it at the list MEMBER: the subject is the value that
//! member holds, which is the WHOLE list as the request sent it (neither sorted nor
//! deduplicated), and the requirement is the element shape's own constraint nested inside
//! `Member must satisfy constraint: [ … ]`. So a client that matches or reports the refusal
//! sees the member it submitted and the value it submitted for it.
//!
//! **The LIST's own length, where CloudFormation counts it itself.** The number of TAGS a
//! stack operation carries is a cap CloudFormation checks before it validates anything else
//! about the request, and it reports it in a sentence of its own rather than in the
//! framework's constraint clause ([`the_tag_cap_this_service_states_itself`]).
//!
//! Each is one rule about a list member of every operation, not about one filter, so both are
//! applied here — once, over the violations the framework's own walk found — rather than in
//! any handler: nothing below re-checks anything, and a request the framework would accept is
//! never refused by this.
//!
//! The grouping, the nesting and the envelope of the ELEMENT clause are the tree's shared
//! ones
//! ([`::service_common::validation_message::aws_validation_refusal_over_elements_stating`]);
//! what is this service's own is the ORDER its own validator lists an enum's value set in
//! ([`super::enum_value_set_in_the_services_own_order`] states the same order for a clause
//! about a plain member, and [`CAPABILITY_VALUE_SET`] the one for the enum this model reaches
//! only as a list ELEMENT), and the list itself, which no violation carries and only the
//! request can answer ([`::service_common::validation::refusing_violations_with_lists`]).
//!
//! ## Where they are applied
//!
//! In the operation wrapper every request of this service passes through
//! ([`super::query_error_envelope::RequestIdEnvelopeOperation`]), because the collecting half
//! needs the REQUEST: `Service::override_refusal` is handed the violations alone, and the
//! value a clause states at a list member is not among them. The cost is that a request whose
//! operation declares such a list is read twice — once here and once in the operation's own
//! sequence — which `services/common/src/validation.rs` records as the core seam this
//! re-read exists only until.

use ::aws_smithy_schema::Schema;
use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::service_common::validation::list_of_element;
use ::service_common::validation_message::{
    aws_validation_refusal_over_elements_stating, element_constraint_set, element_set_requirement,
    requirement,
};
use ::smithy_server_runtime::{Operation, Refusal, Refused, ServerHttpProtocol};

use super::VALIDATION_REFUSAL_CODE;

/// How one operation's refusing violations and submitted lists are collected: the framework's
/// own walk over that operation's input schema, which is why a collector is needed per
/// operation rather than one for the service.
type Collect = fn(&dyn ServerHttpProtocol, &RtRequest) -> Option<(Vec<Violation>, Refused)>;

/// The collector for each operation this module states the refusal of, resolved by the
/// operation's own wire name ([`Operation::NAME`], so no name is spelled twice).
macro_rules! collected_per_operation {
    ( $( $module:ident :: $operation:ident ),* $(,)? ) => {
        /// The collector for the operation `key` names, or `None` for one whose input
        /// declares no list of scalar values — directly or inside a structure it nests (an
        /// operation's deployment targets, its operation preferences) — since those are the
        /// members a clause of this class can be about at all. An operation with no such list
        /// has no list element to report a constraint at, so it is not read twice for nothing.
        fn collector(key: &str) -> Option<Collect> {
            $(
                if key == <crate::ops::$module::$operation<()> as Operation>::NAME {
                    return Some(
                        stated_from_request::<crate::ops::$module::$operation<()>>
                    );
                }
            )*
            None
        }
    };
}

// Every operation of this service whose input declares such a list. The operation TYPE is
// named with a placeholder engine, because nothing here constructs one: only the operation's
// name and its input schema are read, and both are associated constants of the type.
collected_per_operation!(
    continue_update_rollback::ContinueUpdateRollback,
    create_change_set::CreateChangeSet,
    create_stack::CreateStack,
    create_stack_instances::CreateStackInstances,
    create_stack_refactor::CreateStackRefactor,
    create_stack_set::CreateStackSet,
    delete_stack::DeleteStack,
    delete_stack_instances::DeleteStackInstances,
    describe_stack_resource_drifts::DescribeStackResourceDrifts,
    detect_stack_drift::DetectStackDrift,
    detect_stack_set_drift::DetectStackSetDrift,
    import_stacks_to_stack_set::ImportStacksToStackSet,
    list_stack_instance_resource_drifts::ListStackInstanceResourceDrifts,
    list_stack_instances::ListStackInstances,
    list_stack_refactors::ListStackRefactors,
    list_stack_set_operation_results::ListStackSetOperationResults,
    list_stacks::ListStacks,
    update_generated_template::UpdateGeneratedTemplate,
    update_stack::UpdateStack,
    update_stack_instances::UpdateStackInstances,
    update_stack_set::UpdateStackSet,
);

/// The refusal this service states for `req` under the operation `O`, or `None` when the
/// request breaks neither a constraint of a list's ELEMENTS nor the one list LENGTH
/// CloudFormation counts itself — which leaves the framework's own answer, and this service's
/// other wordings of it, exactly as they are.
fn stated_from_request<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    let (violations, lists) =
        ::service_common::validation::refusing_violations_with_lists::<O>(protocol, req);
    // The TAG CAP first: it is the one CloudFormation states before it validates anything
    // else about the request, so a request past it reads that sentence whatever else its
    // lists carry.
    if let Some(refused) = the_tag_cap_this_service_states_itself(&violations) {
        return Some((violations, refused));
    }
    // Only this class is reworded. Everything else — an absent required member, a bound on a
    // plain member, a value outside an enum a plain member targets — keeps the answer it has
    // today.
    if !violations
        .iter()
        .any(|violation| list_of_element(&violation.path).is_some())
    {
        return None;
    }
    let stated = aws_validation_refusal_over_elements_stating(
        &Refusal::Invalid(violations.clone()),
        // A `@pattern` is quoted as the model writes it, which is what the framework's own
        // clause does: this module changes which MEMBER a clause is stated at and nothing
        // about how any requirement reads.
        |pattern| pattern.to_string(),
        // The value a clause stated at a list member quotes: the list the request sent, in
        // the order it sent it.
        |collection| lists.get(collection).cloned(),
        // ...and the requirement it nests, with an enum's value set in the order this service
        // lists it.
        |collection| element_set_as_the_service_states_it(O::INPUT_SCHEMA, collection),
    )?;
    Some((
        violations,
        Refused {
            // The code a CloudFormation client branches on for a refused value, restated
            // because a chosen refusal carries both halves.
            code: VALIDATION_REFUSAL_CODE.to_string(),
            message: stated.message,
        },
    ))
}

/// The member whose list CloudFormation counts ITSELF, as the framework's constraint walk
/// spells the path of a request's own member: the `Tags` every stack operation takes.
const TAGS_MEMBER_PATH: &str = "tags";

/// How this service names that member in its own sentence: the `Tags` the API publishes,
/// rather than the lowerCamel path a constraint clause states a member at.
const TAGS_MEMBER: &str = "Tags";

/// CloudFormation's own refusal of a request carrying more tags than a stack operation takes,
/// in place of the framework's constraint sentence; `None` for a request whose `Tags` member
/// breaks no length bound.
///
/// The number of tags is a cap CloudFormation checks ITSELF, before it validates anything else
/// about the request, and it reports it in a sentence of its own: the member as the API
/// publishes it, the comparison, and the maximum — `Tags must have length less than or equal
/// to <max>` — with none of the constraint clause's `1 validation error detected: Value …`
/// around it and nothing of the submitted list in it. The maximum is the one the member's own
/// declaration states, read off the violation, so the sentence cannot disagree with the list
/// the service accepts.
///
/// Only that member's own LENGTH is restated. Every other member's bound — including the
/// ELEMENTS of the same list, which the rule above states at the member — keeps the wording it
/// has, which is what the recorded refusals of those members carry.
fn the_tag_cap_this_service_states_itself(violations: &[Violation]) -> Option<Refused> {
    violations.iter().find_map(|violation| {
        if violation.path != TAGS_MEMBER_PATH {
            return None;
        }
        let ViolationKind::MaxLength(max) = &violation.kind else {
            return None;
        };
        Some(Refused {
            code: VALIDATION_REFUSAL_CODE.to_string(),
            message: format!("{TAGS_MEMBER} must have length less than or equal to {max}"),
        })
    })
}

/// `Capability`, in the order CloudFormation's OWN input validation lists its value set: the
/// macro acknowledgement first, then the two IAM ones, the narrower before the broader.
///
/// It is not the order the model declares the enum in
/// (`smithy_query(query="shape", shape="Capability")` gives
/// `[CAPABILITY_IAM, CAPABILITY_NAMED_IAM, CAPABILITY_AUTO_EXPAND]`) and it is not a sort of
/// the values either — so a value outside the set is stated from THIS order rather than from
/// the declaration. The set itself is the model's, value for value.
///
/// Stated HERE rather than beside the service's other re-ordered value sets
/// ([`super::stated_value_set`], which is about a clause at a PLAIN member) because this enum
/// is reached only as a list ELEMENT: the one member of this model targeting it is the
/// `Capabilities` list a deploying operation takes, so the clause this module states is the
/// only clause it can appear in.
const CAPABILITY_VALUE_SET: &[&str] = &[
    crate::state::CAPABILITY_AUTO_EXPAND,
    crate::state::template::CAPABILITY_NAMED_IAM,
    crate::state::template::CAPABILITY_IAM,
];

/// The value set this service STATES for the enum whose modelled values are `allowed`, where
/// that enum is one it does not state as the model declares it: the service's shared reading
/// first ([`super::stated_value_set`]), then the element-only enum above.
///
/// Matched as a SET, exactly as the shared reading matches its own entries, so the order the
/// values reached the clause in does not enter into it. `None` for an enum whose declared set
/// IS what the refusal states.
fn element_value_set(allowed: &[String]) -> Option<&'static [&'static str]> {
    if let Some(stated) = super::stated_value_set(allowed) {
        return Some(stated);
    }
    let modelled = crate::ops::types::CAPABILITY_VALUES;
    (modelled.len() == allowed.len()
        && allowed
            .iter()
            .all(|value| modelled.contains(&value.as_str())))
    .then_some(CAPABILITY_VALUE_SET)
}

/// The requirement a clause stated at `collection` nests: the element shape's whole declared
/// constraint set, with an enum's value set as this SERVICE states it
/// ([`element_value_set`]).
///
/// The set itself is the one the shared reading of the schema produces
/// ([`element_constraint_set`]) — the model's, constraint for constraint — and only an enum's
/// own value set is restated as the service states it. `None` where the schema declares no
/// constraint on that member's elements, which leaves the clause the framework's own.
fn element_set_as_the_service_states_it(
    input_schema: &'static Schema,
    collection: &str,
) -> Option<String> {
    let declared = element_constraint_set(&[input_schema], collection)?;
    let requirements: Vec<String> = declared
        .into_iter()
        .map(|kind| {
            let kind = match kind {
                ViolationKind::EnumValue(values) => {
                    match element_value_set(&values) {
                        Some(stated) => ViolationKind::EnumValue(
                            stated.iter().map(|value| (*value).to_string()).collect(),
                        ),
                        None => ViolationKind::EnumValue(values),
                    }
                }
                other => other,
            };
            requirement(kind)
        })
        .collect();
    Some(element_set_requirement(&requirements))
}

/// The refusal this service states for one request, by the operation its routing key names,
/// or `None` for an operation this class cannot arise in and for a request that breaks no
/// such constraint.
pub fn stated(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    let key = protocol.routing_key(req).ok()?;
    collector(key)?(protocol, req)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: an operation whose input declares a list of scalars is collected, and one that
    /// declares none is not — so no request is read twice for a clause that cannot arise in
    /// it.
    #[test]
    fn the_operations_collected_are_the_ones_with_a_list_input() {
        for key in ["ListStacks", "CreateStack", "UpdateStack", "DeleteStack"] {
            assert!(
                collector(key).is_some(),
                "case {key:?}: expected the operation to be collected"
            );
        }
        for key in ["DescribeStacks", "GetStackPolicy", "ListExports", "NotAnOperation"] {
            assert!(
                collector(key).is_none(),
                "case {key:?}: expected the operation not to be collected"
            );
        }
    }
}
