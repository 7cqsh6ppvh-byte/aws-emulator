// SPDX-License-Identifier: CC0-1.0

//! The gateway's INSTANCE authorization, and which of a request's own values its refusal
//! precedes.
//!
//! RULE, as the recorded data-plane responses of this service show it: a call addressed to
//! a resource inside an AWS Supply Chain instance is answered in this order —
//!
//! 1. the request's IDENTIFIER labels and body members are held to the constraints the
//!    model declares for them, and a value outside one is `ValidationException` (HTTP 400)
//!    naming that member. An `instanceId` or an `executionId` outside the modelled `UUID`
//!    form is refused here: a value that is not of the form the service MINTS names nothing
//!    it could authorize or look up;
//! 2. the addressed INSTANCE is authorized, and an `instanceId` that names no instance of
//!    the calling account is `AccessDeniedException` (HTTP 403) carrying the one sentence
//!    this service states for that refusal
//!    ([`crate::state::instance_authorization_failure_message`]);
//! 3. only INSIDE an authorized instance is a resource NAME held to its own constraint. A
//!    name addresses a resource WITHIN the instance, so it is only meaningful once the
//!    instance is — which is why a caller naming no instance of its account is told that,
//!    and not told to correct a resource name in a request that could not have been served
//!    either way.
//!
//! The recorded refusals of the flow-execution routes pin both halves of that order: a call
//! carrying a malformed `executionId` is refused about that member, while a call whose
//! `flowName` is outside its modelled expression and whose `instanceId` names no instance of
//! the account is refused as the authorization failure — the flow name is never mentioned.
//! Both the single-run read and the listing of a flow's runs are recorded answering that
//! way, so the order holds for the whole surface rather than for one route.
//!
//! WHAT LIVES HERE is step 2 for the whole instance-scoped surface — the predicate every
//! instance-scoped handler asks, [`instance_refusal`], which decides whether the addressed
//! instance is one of this account's and states the one sentence the refusal carries — and
//! step 3 for every route of that surface whose URI carries a resource NAME label: the
//! constraint the label is held to once the instance is authorized
//! ([`ResourceNameConstraint`]), and the clause it is refused with
//! ([`resource_name_refusal`]). The boundary walk runs BEFORE any handler
//! (`vendor/smithy-server-runtime/src/operation.rs`: deserialize -> validate -> handle), so
//! a member it validates can never be refused after the store is read; every such label is
//! therefore kept off that walk (`skip_validation` on the input type of each of those
//! routes, e.g. [`crate::ops::types::GetDataIntegrationFlowInput`] and
//! [`crate::ops::types::GetDataIntegrationFlowExecutionInput`]) and held to the same
//! constraint here instead. The CLAUSE and the envelope are the ones every constraint
//! refusal of this service states ([`super::validation`]), so moving WHEN the label is
//! judged does not change what a caller is told when it is — the clause still names the
//! member as the request spells it, which is why the refusal takes that path as an argument.
//!
//! The routes this covers are the ones that ask step 2 and address a resource of the
//! authorized instance BY NAME: the four data-integration flow routes and the two
//! flow-execution routes (`DataIntegrationFlowName`), and the four data-lake namespace
//! routes (`DataLakeNamespaceName`). A route whose only labels are identifiers the service
//! mints (an `instanceId`, an `executionId`, an `eventId`) has no name to hold back, and the
//! data-lake DATASET routes answer an instance this account does not hold with their own
//! not-found rather than this authorization refusal, so step 2 is not what precedes their
//! labels.

use ::smithy_server_runtime::{Violation, ViolationKind};

use crate::state::ComAmazonawsSupplychainGalaxypublicapigatewayState;

/// The sentence an instance-scoped call is refused with when its `instanceId` names no
/// instance of the calling account, or `None` for a call whose addressed instance IS one of
/// this account's.
///
/// This is step 2 of the order above, asked by every instance-scoped handler of this service
/// before it looks the addressed resource up. The store is the only thing consulted: an
/// instance this account holds is exactly an entry of
/// [`ComAmazonawsSupplychainGalaxypublicapigatewayState::instances`], whose records are all
/// owned by the one account this emulator serves — so a well-formed `instanceId` with no
/// entry is a caller naming an instance that does not exist or is not its own, which is the
/// refusal this sentence states ([`crate::state::instance_authorization_failure_message`]).
///
/// The error VARIANT stays with the caller, because the variant is the operation's own
/// (`AccessDeniedException` of that operation's modelled error enum); what is shared is the
/// decision and the sentence, so no handler can drift from either.
pub(crate) fn instance_refusal(
    store: &ComAmazonawsSupplychainGalaxypublicapigatewayState,
    instance_id: &str,
) -> Option<String> {
    if store.instances.contains_key(instance_id) {
        return None;
    }
    Some(crate::state::instance_authorization_failure_message(
        instance_id,
    ))
}

/// The modelled constraint a resource NAME label is held to once its instance is
/// authorized: the published `@length` bounds and the `@pattern` of the string shape the
/// label targets.
///
/// Stated here because the member schema of a route whose name label is kept off the
/// boundary walk does not carry the traits that walk reads any more;
/// [`tests::every_stated_constraint_is_the_one_the_model_declares`] holds each constraint
/// below against the generated schema of a REPORTED shape that binds the same target and
/// does carry them, so a model refresh cannot move a constraint without failing that test.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResourceNameConstraint {
    /// The published minimum length of the shape.
    min_length: i64,
    /// The published maximum length of the shape.
    max_length: i64,
    /// The expression the shape declares, as the model writes it — anchors included. The
    /// CHECK uses it as written; the clause that quotes it is the one place the anchors are
    /// dropped (see [`super::validation`]).
    pattern: &'static str,
}

/// `DataIntegrationFlowName`, the shape every flow name of this service targets — the `name`
/// label of the four flow routes and the `flowName` label of the two flow-execution routes
/// (`smithy_query(query="shape", shape="DataIntegrationFlowName", model_path="services/service-com-amazonaws-supplychain-galaxypublicapigateway/smithy-model/com-amazonaws-supplychain-galaxypublicapigateway.json")`:
/// `@length(min: 1, max: 256)` with `@pattern`).
pub(crate) const DATA_INTEGRATION_FLOW_NAME: ResourceNameConstraint = ResourceNameConstraint {
    min_length: 1,
    max_length: 256,
    pattern: "^[A-Za-z0-9-]+$",
};

/// `DataLakeNamespaceName`, the shape the `name` label of the four data-lake namespace
/// routes targets (the same query with `shape="DataLakeNamespaceName"`:
/// `@length(min: 1, max: 50)` with `@pattern`).
pub(crate) const DATA_LAKE_NAMESPACE_NAME: ResourceNameConstraint = ResourceNameConstraint {
    min_length: 1,
    max_length: 50,
    pattern: "^[a-z0-9_]+$",
};

/// The `ValidationException` message a resource name outside `constraint` is refused with,
/// or `None` for a name the shape admits.
///
/// Reached by each instance-scoped handler whose URI carries a name label, AFTER it has
/// authorized the addressed instance, which is the whole point of the ordering above.
/// `path` is the member path the label sits at, as the REQUEST spells that member (`name` on
/// the flow and namespace routes, `flowName` on the flow-execution routes), so the clause
/// names the member the caller sent whatever moved WHEN it is judged. The constraints are
/// taken in the order the framework's own leaf walk takes them — `@length` before
/// `@pattern` — and EVERY one the value fails is reported, in that order, so a name refused
/// here carries exactly the clauses the boundary would have produced for it and the envelope
/// counts them the same way ([`super::validation::envelope`], the one envelope every
/// constraint refusal of this service is carried in).
pub(crate) fn resource_name_refusal(
    constraint: &ResourceNameConstraint,
    path: &str,
    name: &str,
) -> Option<String> {
    // `@length` on a string counts characters, the way the framework's walk counts them.
    let length = i64::try_from(name.chars().count()).unwrap_or(i64::MAX);
    let mut violations: Vec<Violation> = Vec::new();
    if length < constraint.min_length {
        violations.push(at(path, ViolationKind::MinLength(constraint.min_length)));
    } else if length > constraint.max_length {
        violations.push(at(path, ViolationKind::MaxLength(constraint.max_length)));
    }
    // The expression is a SEPARATE constraint, judged whatever the length did — as the walk
    // judges it — so a name that breaks both is refused about both.
    if !::service_common::unapplied_patterns::modelled_pattern_admits(constraint.pattern, name) {
        violations.push(at(
            path,
            ViolationKind::Pattern(constraint.pattern.to_string()),
        ));
    }
    super::validation::envelope(&violations)
}

/// One violation of `kind` at the `path` label, as the framework's walk reports one: the
/// member path it sits at, and no value — this service's refusals state the member and the
/// requirement alone (see [`super::validation`]).
fn at(path: &str, kind: ViolationKind) -> Violation {
    Violation {
        path: path.to_string(),
        kind,
        value: None,
        sensitive: false,
    }
}

#[cfg(test)]
mod tests {
    use ::aws_smithy_schema_server::constraints::{LengthTrait, PatternTrait};

    use super::*;

    /// The member of a shape the service REPORTS whose schema still carries the modelled
    /// traits: a route whose name label is kept off the boundary walk no longer has them on
    /// its own input schema, while the shape its answer carries binds the same member name
    /// to the same string shape and does carry them.
    fn reported_member(
        schema: &'static ::aws_smithy_schema::Schema,
        member_name: &str,
    ) -> &'static ::aws_smithy_schema::Schema {
        schema
            .members()
            .iter()
            .copied()
            .find(|member| member.member_name() == Some(member_name))
            .unwrap_or_else(|| panic!("the reported shape declares a {member_name} member"))
    }

    /// RULE: every bound and expression stated above is the one the MODEL declares, so a
    /// model refresh that moves one fails here rather than leaving the restatement behind.
    ///
    /// One row per constraint this module states, each paired with a shape the service
    /// REPORTS that binds a member to the same string shape: `DataIntegrationFlowExecution`
    /// binds `flowName` to `DataIntegrationFlowName`, and `DataLakeNamespace` binds `name`
    /// to `DataLakeNamespaceName`.
    #[test]
    fn every_stated_constraint_is_the_one_the_model_declares() {
        let rows: Vec<(
            &str,
            ResourceNameConstraint,
            &'static ::aws_smithy_schema::Schema,
            &str,
        )> = vec![
            (
                "DataIntegrationFlowName",
                DATA_INTEGRATION_FLOW_NAME,
                &crate::ops::types::DataIntegrationFlowExecution::SCHEMA,
                "flowName",
            ),
            (
                "DataLakeNamespaceName",
                DATA_LAKE_NAMESPACE_NAME,
                &crate::ops::types::DataLakeNamespace::SCHEMA,
                "name",
            ),
        ];
        for (case, constraint, schema, member_name) in rows {
            let member = reported_member(schema, member_name);
            let traits = member.traits().expect("the member carries its constraints");
            let length = traits
                .get(&LengthTrait::TRAIT_ID)
                .and_then(|held| held.as_any().downcast_ref::<LengthTrait>())
                .copied()
                .expect("the shape declares a @length");
            assert_eq!(
                (length.min, length.max),
                (Some(constraint.min_length), Some(constraint.max_length)),
                "case {case:?}: expected the stated bounds, got {length:?}"
            );
            let pattern = traits
                .get(&PatternTrait::TRAIT_ID)
                .and_then(|held| held.as_any().downcast_ref::<PatternTrait>())
                .map(|declared| declared.regex)
                .expect("the shape declares a @pattern");
            assert_eq!(
                pattern, constraint.pattern,
                "case {case:?}: expected the stated expression, got {pattern:?}"
            );
        }
    }

    /// RULE: a name the shape admits is not refused, and one outside it is refused with the
    /// clauses the boundary states for the constraint classes it breaks — the `@length`
    /// bounds before the expression, and BOTH when the name breaks both — at the member path
    /// the request spells the label.
    #[test]
    fn a_resource_name_outside_the_modelled_constraint_carries_the_boundary_clause() {
        fn clause(path: &str, requirement: &str) -> String {
            format!("Value at '{path}' failed to satisfy constraint: {requirement}")
        }
        fn one(path: &str, requirement: &str) -> Option<String> {
            Some(format!(
                "1 validation error detected: {}",
                clause(path, requirement)
            ))
        }
        fn two(path: &str, first: &str, second: &str) -> Option<String> {
            Some(format!(
                "2 validation errors detected: {}; {}",
                clause(path, first),
                clause(path, second)
            ))
        }
        let too_short = "Member must have length greater than or equal to 1";
        let flow_too_long = "Member must have length less than or equal to 256";
        let flow_outside = "Member must satisfy regular expression pattern: [A-Za-z0-9-]+";
        let namespace_too_long = "Member must have length less than or equal to 50";
        let namespace_outside = "Member must satisfy regular expression pattern: [a-z0-9_]+";
        let flow_max = DATA_INTEGRATION_FLOW_NAME.max_length as usize;
        let namespace_max = DATA_LAKE_NAMESPACE_NAME.max_length as usize;
        // Rows cross the two constraints of this surface and the two member paths it spells
        // a name at with the form of the name: both published length bounds, one past each,
        // the alphabet each expression admits or refuses, and names breaking both classes.
        let rows: Vec<(&str, &ResourceNameConstraint, &str, String, Option<String>)> = vec![
            (
                "the shortest flow name the shape admits",
                &DATA_INTEGRATION_FLOW_NAME,
                "flowName",
                "a".to_string(),
                None,
            ),
            (
                "the longest flow name the shape admits",
                &DATA_INTEGRATION_FLOW_NAME,
                "flowName",
                "f".repeat(flow_max),
                None,
            ),
            (
                "a mixed-case, digit-bearing, hyphenated flow name",
                &DATA_INTEGRATION_FLOW_NAME,
                "name",
                "Orders-Flow-2026".to_string(),
                None,
            ),
            (
                // Also outside the expression, which demands at least one character: the
                // walk judges both constraints, so both clauses are stated.
                "an empty flow name",
                &DATA_INTEGRATION_FLOW_NAME,
                "flowName",
                String::new(),
                two("flowName", too_short, flow_outside),
            ),
            (
                "one character past the longest flow name",
                &DATA_INTEGRATION_FLOW_NAME,
                "flowName",
                "f".repeat(flow_max + 1),
                one("flowName", flow_too_long),
            ),
            (
                "a flow name carrying an underscore, at the execution routes' member",
                &DATA_INTEGRATION_FLOW_NAME,
                "flowName",
                "orders_flow".to_string(),
                one("flowName", flow_outside),
            ),
            (
                "a flow name carrying an underscore, at the flow routes' member",
                &DATA_INTEGRATION_FLOW_NAME,
                "name",
                "orders_flow".to_string(),
                one("name", flow_outside),
            ),
            (
                "a flow name carrying a space",
                &DATA_INTEGRATION_FLOW_NAME,
                "name",
                "orders flow".to_string(),
                one("name", flow_outside),
            ),
            (
                "a flow name carrying a path separator",
                &DATA_INTEGRATION_FLOW_NAME,
                "name",
                "orders/flow".to_string(),
                one("name", flow_outside),
            ),
            (
                // Both constraints broken: both clauses, counted by the envelope, in the
                // order the walk judges them.
                "a flow name past the longest one AND outside the expression",
                &DATA_INTEGRATION_FLOW_NAME,
                "name",
                "_".repeat(flow_max + 1),
                two("name", flow_too_long, flow_outside),
            ),
            (
                "the shortest namespace name the shape admits",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                "n".to_string(),
                None,
            ),
            (
                "the longest namespace name the shape admits",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                "z".repeat(namespace_max),
                None,
            ),
            (
                "a namespace name of letters, digits and underscores",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                "zone_42_raw".to_string(),
                None,
            ),
            (
                // A hyphen is inside the flow expression and outside this one, which is why
                // each constraint travels with the label it belongs to.
                "a namespace name carrying a hyphen",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                "zone-42".to_string(),
                one("name", namespace_outside),
            ),
            (
                "a namespace name carrying uppercase",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                "Orders".to_string(),
                one("name", namespace_outside),
            ),
            (
                "one character past the longest namespace name",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                "z".repeat(namespace_max + 1),
                one("name", namespace_too_long),
            ),
            (
                "an empty namespace name",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                String::new(),
                two("name", too_short, namespace_outside),
            ),
            (
                "a namespace name past the longest one AND outside the expression",
                &DATA_LAKE_NAMESPACE_NAME,
                "name",
                "Z".repeat(namespace_max + 1),
                two("name", namespace_too_long, namespace_outside),
            ),
        ];
        for (case, constraint, path, name, expected) in rows {
            let actual = resource_name_refusal(constraint, path, &name);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
