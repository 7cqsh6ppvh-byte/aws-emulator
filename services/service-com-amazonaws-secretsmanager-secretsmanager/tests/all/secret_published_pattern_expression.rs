// SPDX-License-Identifier: CC0-1.0

//! Which rendering of a `@pattern` expression a clause of this service quotes back.
//!
//! THE RULE: the expression a clause quotes is the one this service PUBLISHES for the
//! member's shape, which for some of this model's shapes is the whole-value form the model
//! writes — anchors included — and for the others the same expression without the pair
//! wrapped around it. The published form belongs to the SHAPE, so it is the same wherever a
//! request carries a member targeting it: at any depth, and at any position of a list.
//!
//! Why it matters: the echoed expression is what a client uses to fix its input, and an
//! unanchored expression describes a strictly weaker rule than the anchored one being
//! enforced — a client that trusts it keeps sending values the service rejects.
//!
//! The rows span what the rule generalises over rather than one recorded request: both
//! renderings, the operations that carry each member, the depth the member sits at (inside a
//! structure, and inside a structure that is an element of a list), the position of that
//! element, and the accepted side — a value the published expression admits.

use serde_json::{json, Value};

use crate::secret_kms_key_state::Emulator;

/// The code every constraint report of this service travels under.
const CONSTRAINT_CODE: &str = "ValidationException";

/// A replica Region's code as the model writes its expression: `RegionType` is `@pattern`
/// `^([a-z]+-)+\d+$` (`smithy_query(query="shape",shape="ReplicaRegionType")`), and this
/// service publishes it as declared.
const REGION_EXPRESSION: &str = r"^([a-z]+-)+\d+$";

/// A rotation window's expression as this service publishes it: the model writes
/// `^[0-9]+h$` (`smithy_query(query="shape",shape="RotationRulesType")`) and the published
/// form drops the pair wrapped around it.
const DURATION_EXPRESSION: &str = "[0-9]+h";

/// A Region code outside what the Region expression admits: an Availability Zone's suffix
/// makes the value end in a letter, which the expression's last run of digits excludes.
const NOT_A_REGION_CODE: &str = "us-east-1a";

/// A Region code the expression admits, and that names a published AWS Region.
const A_REGION_CODE: &str = "us-east-1";

/// The report one broken pattern earns.
fn one_violation(value: &str, path: &str, expression: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{path}' failed to satisfy \
         constraint: Member must satisfy regular expression pattern: {expression}"
    )
}

/// THE RULE: every clause quotes the expression this service publishes for the member's
/// shape, at whatever depth and position the request carried that member.
#[tokio::test]
async fn a_pattern_clause_quotes_the_expression_this_service_publishes() {
    let emulator = Emulator::new();
    let secret = "published-expression-addressed";
    emulator
        .sm_ok(
            "CreateSecret",
            &json!({"Name": secret, "SecretString": "v"}),
            secret,
        )
        .await;

    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a replica Region code a create names",
            "CreateSecret",
            json!({
                "Name": "published-expression-create",
                "AddReplicaRegions": [{"Region": NOT_A_REGION_CODE}],
            }),
            one_violation(
                NOT_A_REGION_CODE,
                "addReplicaRegions.1.member.region",
                REGION_EXPRESSION,
            ),
        ),
        (
            "a replica Region code a replication names, at a later position",
            "ReplicateSecretToRegions",
            json!({
                "SecretId": secret,
                "AddReplicaRegions": [
                    {"Region": A_REGION_CODE},
                    {"Region": NOT_A_REGION_CODE},
                ],
            }),
            one_violation(
                NOT_A_REGION_CODE,
                "addReplicaRegions.2.member.region",
                REGION_EXPRESSION,
            ),
        ),
        (
            "a rotation window, published without the pair",
            "RotateSecret",
            json!({"SecretId": secret, "RotationRules": {"Duration": "1x"}}),
            one_violation("1x", "rotationRules.duration", DURATION_EXPRESSION),
        ),
    ];

    for (case, operation, body, expected) in rows {
        let (code, message) = emulator.sm_err(operation, &body, case).await;
        assert_eq!(
            code, CONSTRAINT_CODE,
            "case {case:?}: expected the constraint class, got {code:?} with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// The accepted side of the same rule: a value the published expression admits is served, so
/// the clause above states a rule the service really enforces at that member.
#[tokio::test]
async fn a_value_the_published_expression_admits_is_served() {
    let emulator = Emulator::new();
    let case = "a create naming a Region the expression admits";
    emulator
        .sm_ok(
            "CreateSecret",
            &json!({
                "Name": "published-expression-admitted",
                "SecretString": "v",
                "AddReplicaRegions": [{"Region": A_REGION_CODE}],
            }),
            case,
        )
        .await;
}
