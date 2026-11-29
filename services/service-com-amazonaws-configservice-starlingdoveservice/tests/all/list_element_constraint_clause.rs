// SPDX-License-Identifier: CC0-1.0

//! The clause Config states for a constraint one of a LIST's ELEMENTS broke, on the wire.
//!
//! The validating walk checks a list's element shape on each ELEMENT and reports it there,
//! at an indexed position and with the one constraint that failed. Config states such a
//! refusal ONCE at the list MEMBER instead: the list the request carried as the value, and
//! the WHOLE set an element has to satisfy nested inside
//! `Member must satisfy constraint: [ … ]` — so a caller is told what every element of that
//! member has to satisfy, and two offending elements of one list are one validation error
//! rather than two.
//!
//! Pinned over a TABLE of inputs rather than one recorded call: which list member the
//! elements sit at and how deep in the request, how many of them offended, and whether the
//! element shape's set is one constraint or several. Every case drives the emulator the way
//! a client does, through the same `MultiServiceRouter` the production router builds,
//! reusing the `Emulator` harness `config_setup_and_rule_loop` provides.

use serde_json::{json, Value};

use crate::config_setup_and_rule_loop::Emulator;

/// The set an account id has to satisfy, as a clause states it: the two length bounds the
/// twelve digits of `AccountId`'s `@pattern` fix, then the expression itself
/// (`smithy_query(query="shape", shape="AccountId")` gives `^\d{12}$`, which a clause
/// advertises without the whole-value anchors).
const ACCOUNT_ID_SET: &str = "Member must satisfy constraint: [Member must have length less \
                              than or equal to 12, Member must have length greater than or \
                              equal to 12, Member must satisfy regular expression pattern: \
                              \\d{12}]";

/// Call `operation`, require a 400 `ValidationException`, and return the message.
async fn refusal(emulator: &Emulator, operation: &str, body: &Value) -> String {
    let (status, parsed) = emulator.call(operation, body).await;
    let code = parsed
        .get("__type")
        .and_then(Value::as_str)
        .map(|wire| wire.rsplit('#').next().unwrap_or(wire))
        .unwrap_or("<none>");
    assert_eq!(
        (status, code),
        (400, "ValidationException"),
        "{operation}: expected HTTP 400 ValidationException, got {status} with {parsed}"
    );
    parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{operation}: expected a message in {parsed}"))
        .to_string()
}

/// A `PutConfigurationAggregator` body whose single account source carries `ids`.
fn aggregator(name: &str, ids: Value) -> Value {
    json!({
        "ConfigurationAggregatorName": name,
        "AccountAggregationSources": [{ "AccountIds": ids, "AllAwsRegions": true }],
    })
}

#[tokio::test]
async fn an_account_id_list_is_stated_at_the_list_member() {
    // Rows differ along how many of the list's elements offended and what they carried:
    // one id shorter than an account id, one longer, one of the right length but not
    // digits, two offending ids in one list, and one offending id beside a well-formed
    // one — which is where the quoted list has to carry BOTH elements.
    let account = emulator_server::emulator_account_id().to_string();
    let rows: [(&str, Value, &str); 5] = [
        ("one id shorter than an account id", json!(["12345"]), "[12345]"),
        (
            "one id longer than an account id",
            json!(["0123456789012345"]),
            "[0123456789012345]",
        ),
        (
            "one id of the right length but not digits",
            json!(["not-an-acct1"]),
            "[not-an-acct1]",
        ),
        (
            "two offending ids in one list",
            json!(["12345", "nope"]),
            "[12345, nope]",
        ),
        (
            "an offending id beside a well-formed one",
            json!([account.clone(), "12345"]),
            "[<account>, 12345]",
        ),
    ];

    for (case, ids, quoted) in rows {
        let emulator = Emulator::new();
        let message = refusal(
            &emulator,
            "PutConfigurationAggregator",
            &aggregator("aggregated", ids),
        )
        .await;
        let quoted = quoted.replace("<account>", &account);
        let expected = format!(
            "1 validation error detected: Value '{quoted}' at \
             'accountAggregationSources.1.member.accountIds' failed to satisfy constraint: \
             {ACCOUNT_ID_SET}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );

        // Atomic: the refused aggregator never comes into existence.
        let described = emulator
            .ok("DescribeConfigurationAggregators", &json!({}))
            .await;
        assert_eq!(
            described["ConfigurationAggregators"],
            json!([]),
            "case {case:?}: a refused write must create no aggregator, got {described}"
        );
    }
}

#[tokio::test]
async fn one_clause_per_offending_list_in_one_request() {
    // Two different list members of one request, each carrying an offending element: one
    // clause per LIST, so the envelope counts two. The rule-name set also shows that the
    // set stated is the element shape's WHOLE set — the submitted name breaks only its
    // `@pattern`, and both length bounds are stated with it (`smithy_query(query="shape",
    // shape="ConfigRuleName")` gives `@length` 1..128 and `@pattern` `\S`).
    let emulator = Emulator::new();
    let body = json!({
        "ConfigRuleNames": [" ", "well-formed"],
        "ComplianceTypes": ["NOT_A_TYPE"],
    });
    let message = refusal(&emulator, "DescribeComplianceByConfigRule", &body).await;
    let rule_name_set = "Member must satisfy constraint: [Member must have length less than \
                         or equal to 128, Member must have length greater than or equal to \
                         1, Member must satisfy regular expression pattern: \\S]";
    assert!(
        message.contains(&format!(
            "Value '[ , well-formed]' at 'configRuleNames' failed to satisfy constraint: \
             {rule_name_set}"
        )),
        "case \"the rule-name list\": expected one clause stating the element set, got \
         {message:?}"
    );
    assert!(
        message.contains(
            "Value '[NOT_A_TYPE]' at 'complianceTypes' failed to satisfy constraint: Member \
             must satisfy constraint: [Member must satisfy enum value set: ["
        ),
        "case \"the compliance-type list\": expected one clause stating the element set, \
         got {message:?}"
    );
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case \"two offending lists\": expected two clauses, got {message:?}"
    );
}

#[tokio::test]
async fn another_lists_element_set_is_stated_the_same_way() {
    // The rule is not the account-id member's: a list of ENUMERATED elements is stated at
    // its own member too, with the value set that type admits nested in the same way. The
    // member is `ComplianceTypes` of `DescribeComplianceByConfigRule`
    // (`smithy_query(query="operation", operation="DescribeComplianceByConfigRule")`).
    let emulator = Emulator::new();
    for (case, submitted, quoted) in [
        ("one value outside the type", json!(["NOT_A_TYPE"]), "[NOT_A_TYPE]"),
        (
            "the wrong case of a value the type carries",
            json!(["compliant"]),
            "[compliant]",
        ),
        (
            "two values outside the type",
            json!(["NOT_A_TYPE", "nor-this"]),
            "[NOT_A_TYPE, nor-this]",
        ),
    ] {
        let message = refusal(
            &emulator,
            "DescribeComplianceByConfigRule",
            &json!({ "ComplianceTypes": submitted }),
        )
        .await;
        let opening =
            format!("1 validation error detected: Value '{quoted}' at 'complianceTypes' ");
        assert!(
            message.starts_with(&opening),
            "case {case:?}: expected the clause to open with {opening:?}, got {message:?}"
        );
        assert!(
            message.contains(
                "failed to satisfy constraint: Member must satisfy constraint: [Member must \
                 satisfy enum value set: ["
            ),
            "case {case:?}: expected the element set nested in the clause, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_constraint_the_list_itself_broke_keeps_its_own_clause() {
    // The grouping is about a constraint the ELEMENTS broke. A constraint the list ITSELF
    // broke — its own `@length` — keeps its own clause at the same member, with no nested
    // set: `AccountAggregationSource$AccountIds` declares a minimum of one
    // (`smithy_query(query="shape", shape="AccountAggregationSourceAccountList")`).
    let emulator = Emulator::new();
    let message = refusal(
        &emulator,
        "PutConfigurationAggregator",
        &aggregator("no-ids", json!([])),
    )
    .await;
    let expected = "1 validation error detected: Value '0 items' at \
                    'accountAggregationSources.1.member.accountIds' failed to satisfy \
                    constraint: Member must have length greater than or equal to 1";
    assert_eq!(
        message, expected,
        "case \"an empty account-id list\": expected {expected:?}, got {message:?}"
    );
}
