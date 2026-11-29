// SPDX-License-Identifier: CC0-1.0

//! What `PutConfigRule` admits as a Config Custom Policy rule, end to end over the wire.
//!
//! A rule whose `Source.Owner` is `CUSTOM_POLICY` is evaluated by running the Guard policy
//! document its `Source.CustomPolicyDetails` carries, under the runtime those details name
//! — so the rule is DEFINED by those details, and Config refuses to write one whose details
//! are not there or whose runtime is not one it offers. Two legs of that rule are pinned
//! here, each over a TABLE of inputs rather than one call:
//!
//! 1. details ABSENT for that owner: 400 `InvalidParameterValueException` with the fixed
//!    sentence naming the member, and no rule;
//! 2. a `PolicyRuntime` outside the one expression the model publishes for it: 400
//!    `ValidationException` naming the member's position and that expression, and no rule.
//!
//! Every refusal is atomic: after it the account holds no rule of that name, so neither
//! `DescribeConfigRules` nor `GetCustomRulePolicy` resolves it. The control legs — the
//! documents Config DOES store — are in `config_custom_rule_policy`.
//!
//! Every case drives the emulator the way a client does, through the same
//! `MultiServiceRouter` the production router builds, reusing the `Emulator` harness
//! `config_setup_and_rule_loop` provides.

use serde_json::{json, Value};

use crate::config_setup_and_rule_loop::{with_recorder_and_channel, Emulator};

/// The expression a `PolicyRuntime` clause advertises: the model's own pattern
/// (`smithy_query(query="shape", shape="PolicyRuntime")` gives `^guard\-2\.x\.x$`) without
/// the whole-value anchors Config drops from a clause.
const POLICY_RUNTIME_EXPRESSION: &str = r"guard\-2\.x\.x";

/// The position a `PolicyRuntime` clause names, as the validating walk spells the path
/// through `PutConfigRule`'s input and the `ConfigRule` and `Source` structures it wraps.
const POLICY_RUNTIME_PATH: &str = "configRule.source.customPolicyDetails.policyRuntime";

/// A `PutConfigRule` body for a Custom Policy rule named `name` whose `Source` carries
/// `details` as its `CustomPolicyDetails` — or none at all, when `details` is null.
fn policy_rule(name: &str, details: Value) -> Value {
    let mut source = json!({ "Owner": "CUSTOM_POLICY" });
    if !details.is_null() {
        source["CustomPolicyDetails"] = details;
    }
    json!({ "ConfigRule": { "ConfigRuleName": name, "Source": source } })
}

/// Call `operation`, require a 400, and return the error code and the message.
async fn refusal(emulator: &Emulator, operation: &str, body: &Value) -> (String, String) {
    let (status, parsed) = emulator.call(operation, body).await;
    assert_eq!(
        status, 400,
        "{operation}: expected HTTP 400, got {status} with body {parsed}"
    );
    let code = parsed
        .get("__type")
        .and_then(Value::as_str)
        .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
        .unwrap_or_else(|| format!("<no __type in {parsed}>"));
    let message = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (code, message)
}

/// After a refused write the account holds no rule of that name: the two reads that
/// resolve a Custom Policy rule both answer `NoSuchConfigRuleException`.
async fn holds_no_rule(emulator: &Emulator, case: &str, name: &str) {
    let described = emulator.ok("DescribeConfigRules", &json!({})).await;
    let names: Vec<&str> = described["ConfigRules"]
        .as_array()
        .map(|rules| {
            rules
                .iter()
                .filter_map(|rule| rule["ConfigRuleName"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !names.contains(&name),
        "case {case:?}: a refused write must create no rule, got {names:?}"
    );

    let (code, _) = refusal(
        emulator,
        "GetCustomRulePolicy",
        &json!({ "ConfigRuleName": name }),
    )
    .await;
    assert_eq!(
        code, "NoSuchConfigRuleException",
        "case {case:?}: the refused rule has no policy document to read, got {code}"
    );
}

#[tokio::test]
async fn a_custom_policy_rule_without_its_details_is_refused() {
    // Rows differ along HOW the details are missing — absent altogether, which is the
    // cross-field requirement no single-member constraint can express, and present as the
    // empty object, which carries neither member the model requires of them and is
    // therefore the boundary walk's own refusal.
    let rows: [(&str, &str, Value, &str); 2] = [
        (
            "no CustomPolicyDetails at all",
            "no-details",
            Value::Null,
            "InvalidParameterValueException",
        ),
        (
            "CustomPolicyDetails carrying neither required member",
            "empty-details",
            json!({}),
            "ValidationException",
        ),
    ];

    for (case, name, details, expected_code) in rows {
        let emulator = Emulator::new();
        with_recorder_and_channel(&emulator).await;
        let (code, message) =
            refusal(&emulator, "PutConfigRule", &policy_rule(name, details)).await;
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected {expected_code}, got {code} {message:?}"
        );
        if code == "InvalidParameterValueException" {
            assert_eq!(
                message, "CustomPolicyDetails is required when Owner is CUSTOM_POLICY",
                "case {case:?}: expected the fixed sentence naming the member, got \
                 {message:?}"
            );
        }
        holds_no_rule(&emulator, case, name).await;
    }
}

#[tokio::test]
async fn a_runtime_outside_the_published_expression_is_refused() {
    // Rows differ along HOW the submitted runtime falls outside the one expression the
    // model publishes: another Guard generation, a truncated spelling, the wrong case, one
    // carrying the published value with more after it, one with leading space, and the
    // empty string.
    for runtime in [
        "guard-1.x.x",
        "guard-2.x",
        "GUARD-2.X.X",
        "guard-2.x.x.x",
        " guard-2.x.x",
        "",
    ] {
        let emulator = Emulator::new();
        with_recorder_and_channel(&emulator).await;
        let name = "bad-runtime";
        let (code, message) = refusal(
            &emulator,
            "PutConfigRule",
            &policy_rule(
                name,
                json!({
                    "PolicyRuntime": runtime,
                    "PolicyText": "rule tagged { Resources exists }",
                }),
            ),
        )
        .await;
        assert_eq!(
            code, "ValidationException",
            "case {runtime:?}: expected ValidationException, got {code} {message:?}"
        );
        // The envelope, the position and the expression; the empty string also breaks the
        // member's length minimum, so the envelope may count more than one clause.
        assert!(
            message.contains(&format!(
                "at '{POLICY_RUNTIME_PATH}' failed to satisfy constraint: Member must \
                 satisfy regular expression pattern: {POLICY_RUNTIME_EXPRESSION}"
            )),
            "case {runtime:?}: expected a clause naming {POLICY_RUNTIME_PATH} and \
             {POLICY_RUNTIME_EXPRESSION}, got {message:?}"
        );
        assert!(
            message.contains("validation error"),
            "case {runtime:?}: expected the validation envelope, got {message:?}"
        );
        holds_no_rule(&emulator, runtime, name).await;
    }
}
