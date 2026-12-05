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
//!    and not told to correct a flow name in a request that could not have been served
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
//! step 3 for this service's flow-execution surface: the constraint the
//! `flowName` label is held to once the instance is authorized, and the clause it is refused
//! with. The boundary walk runs BEFORE any handler
//! (`vendor/smithy-server-runtime/src/operation.rs`: deserialize -> validate -> handle), so
//! a member it validates can never be refused after the store is read; the label is
//! therefore kept off that walk (`skip_validation` on
//! [`crate::ops::types::GetDataIntegrationFlowExecutionInput`] and on
//! [`crate::ops::types::ListDataIntegrationFlowExecutionsInput`]) and held to the same
//! constraint here instead. The CLAUSE and the envelope are the ones every constraint
//! refusal of this service states ([`super::validation`]), so moving WHEN the label is
//! judged does not change what a caller is told when it is.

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

/// The published minimum length of `DataIntegrationFlowName`
/// (`smithy_query(query="operation", operation="GetDataIntegrationFlowExecution", model_path="services/service-com-amazonaws-supplychain-galaxypublicapigateway/smithy-model/com-amazonaws-supplychain-galaxypublicapigateway.json")`:
/// `flowName` targets `DataIntegrationFlowName`, `@length(min: 1, max: 256)` with
/// `@pattern`).
///
/// Stated here because the member schema of neither flow-execution route carries the traits
/// the boundary walk reads any more;
/// [`tests::the_stated_constraint_is_the_one_the_model_declares`] holds the three values
/// below against the generated schema of the `DataIntegrationFlowExecution` shape, which
/// binds the same `flowName` member to the same target and does carry them, so a model
/// refresh cannot move the constraint without failing that test.
const FLOW_NAME_MIN_LENGTH: i64 = 1;

/// The published maximum length of `DataIntegrationFlowName`.
const FLOW_NAME_MAX_LENGTH: i64 = 256;

/// The expression `DataIntegrationFlowName` declares, as the model writes it — anchors
/// included. The CHECK uses it as written; the clause that quotes it is the one place the
/// anchors are dropped (see [`super::validation`]).
const FLOW_NAME_PATTERN: &str = "^[A-Za-z0-9-]+$";

/// The `ValidationException` message a `flowName` outside its modelled constraint is refused
/// with, or `None` for a name the model admits.
///
/// Reached by each flow-execution handler AFTER it has authorized the addressed instance,
/// which is the whole point of the ordering above. The constraints are taken in the order
/// the framework's own leaf walk takes them — `@length` before `@pattern` — and EVERY one the
/// value fails is reported, in that order, so a name refused here carries exactly the
/// clauses the boundary would have produced for it and the envelope counts them the same way
/// ([`super::validation::envelope`], the one envelope every constraint refusal of this
/// service is carried in).
pub(crate) fn flow_name_refusal(flow_name: &str) -> Option<String> {
    // `@length` on a string counts characters, the way the framework's walk counts them.
    let length = i64::try_from(flow_name.chars().count()).unwrap_or(i64::MAX);
    let mut violations: Vec<Violation> = Vec::new();
    if length < FLOW_NAME_MIN_LENGTH {
        violations.push(at_flow_name(ViolationKind::MinLength(FLOW_NAME_MIN_LENGTH)));
    } else if length > FLOW_NAME_MAX_LENGTH {
        violations.push(at_flow_name(ViolationKind::MaxLength(FLOW_NAME_MAX_LENGTH)));
    }
    // The expression is a SEPARATE constraint, judged whatever the length did — as the walk
    // judges it — so a name that breaks both is refused about both.
    if !::service_common::unapplied_patterns::modelled_pattern_admits(
        FLOW_NAME_PATTERN,
        flow_name,
    ) {
        violations.push(at_flow_name(ViolationKind::Pattern(
            FLOW_NAME_PATTERN.to_string(),
        )));
    }
    super::validation::envelope(&violations)
}

/// One violation of `kind` at the `flowName` label, as the framework's walk reports one: the
/// member path it sits at, and no value — this service's refusals state the member and the
/// requirement alone (see [`super::validation`]).
fn at_flow_name(kind: ViolationKind) -> Violation {
    Violation {
        path: "flowName".to_string(),
        kind,
        value: None,
        sensitive: false,
    }
}

#[cfg(test)]
mod tests {
    use ::aws_smithy_schema_server::constraints::{LengthTrait, PatternTrait};

    use super::*;

    /// The `flowName` member whose schema still carries the modelled traits: the
    /// `DataIntegrationFlowExecution` shape both flow-execution routes REPORT binds the same
    /// member name to the same `DataIntegrationFlowName` target.
    fn sibling_flow_name_member() -> &'static ::aws_smithy_schema::Schema {
        crate::ops::types::DataIntegrationFlowExecution::SCHEMA
            .members()
            .iter()
            .copied()
            .find(|member| member.member_name() == Some("flowName"))
            .expect("the reported execution shape declares a flowName member")
    }

    /// RULE: the bounds and the expression stated above are the ones the MODEL declares, so
    /// a model refresh that moves them fails here rather than leaving this check behind.
    #[test]
    fn the_stated_constraint_is_the_one_the_model_declares() {
        let member = sibling_flow_name_member();
        let traits = member.traits().expect("the member carries its constraints");
        let length = traits
            .get(&LengthTrait::TRAIT_ID)
            .and_then(|held| held.as_any().downcast_ref::<LengthTrait>())
            .copied()
            .expect("the shape declares a @length");
        assert_eq!(
            (length.min, length.max),
            (Some(FLOW_NAME_MIN_LENGTH), Some(FLOW_NAME_MAX_LENGTH)),
            "case \"the modelled @length\": expected the stated bounds, got {length:?}"
        );
        let pattern = traits
            .get(&PatternTrait::TRAIT_ID)
            .and_then(|held| held.as_any().downcast_ref::<PatternTrait>())
            .map(|declared| declared.regex)
            .expect("the shape declares a @pattern");
        assert_eq!(
            pattern, FLOW_NAME_PATTERN,
            "case \"the modelled @pattern\": expected the stated expression, got {pattern:?}"
        );
    }

    /// RULE: a name the model admits is not refused, and one outside it is refused with the
    /// clauses the boundary states for the constraint classes it breaks — the `@length`
    /// bounds before the expression, and BOTH when the name breaks both.
    #[test]
    fn a_flow_name_outside_the_modelled_constraint_carries_the_boundary_clause() {
        let clause = |requirement: &str| {
            format!(
                "Value at 'flowName' failed to satisfy constraint: {requirement}"
            )
        };
        let one = |requirement: &str| Some(format!("1 validation error detected: {}", clause(requirement)));
        let too_long = "Member must have length less than or equal to 256";
        let outside = "Member must satisfy regular expression pattern: [A-Za-z0-9-]+";
        // Rows differ along the form of the name: both published length bounds, one past
        // each, the alphabet the expression admits or refuses, and a name breaking both.
        let rows: Vec<(&str, String, Option<String>)> = vec![
            ("the shortest name the shape admits", "a".to_string(), None),
            (
                "the longest name the shape admits",
                "f".repeat(FLOW_NAME_MAX_LENGTH as usize),
                None,
            ),
            (
                "a mixed-case, digit-bearing, hyphenated name",
                "Orders-Flow-2026".to_string(),
                None,
            ),
            (
                // Also outside the expression, which demands at least one character: the
                // walk judges both constraints, so both clauses are stated.
                "an empty name",
                String::new(),
                Some(format!(
                    "2 validation errors detected: {}; {}",
                    clause("Member must have length greater than or equal to 1"),
                    clause(outside)
                )),
            ),
            (
                "one character past the longest name",
                "f".repeat(FLOW_NAME_MAX_LENGTH as usize + 1),
                one(too_long),
            ),
            (
                "a name carrying an underscore",
                "orders_flow".to_string(),
                one(outside),
            ),
            (
                "a name carrying a space",
                "orders flow".to_string(),
                one(outside),
            ),
            (
                "a name carrying a path separator",
                "orders/flow".to_string(),
                one(outside),
            ),
            (
                // Both constraints broken: both clauses, counted by the envelope, in the
                // order the walk judges them.
                "a name past the longest one AND outside the expression",
                "_".repeat(FLOW_NAME_MAX_LENGTH as usize + 1),
                Some(format!(
                    "2 validation errors detected: {}; {}",
                    clause(too_long),
                    clause(outside)
                )),
            ),
        ];
        for (case, name, expected) in rows {
            let actual = flow_name_refusal(&name);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
