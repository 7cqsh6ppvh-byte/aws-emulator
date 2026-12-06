// SPDX-License-Identifier: CC0-1.0

//! WHICH rules a deployed conformance pack reports compliance for.
//!
//! The rule under test: **a conformance pack's Config rules are what its DEPLOYMENT
//! creates, so `DescribeConformancePackCompliance` reports one
//! `ConformancePackRuleCompliance` entry per rule the pack deployed from the moment that
//! deployment settles — each named as the deployment named it and carrying the
//! `ComplianceType` that rule's own evaluation results roll up to, which is
//! `INSUFFICIENT_DATA` for a rule Config has produced no result for ("If Config has no
//! evaluation results for the rule, it returns INSUFFICIENT_DATA"). While the deployment is
//! still in progress the pack has deployed no rule yet, so the list is the empty one the
//! model's `@length(min: 0)` allows.**
//!
//! That is what makes a pack-deployed rule DISCOVERABLE: the name a caller then uses for
//! `PutExternalEvaluation`, `GetComplianceDetailsByConfigRule` and
//! `StartRemediationExecution` is the one this report carries, and it carries it before any
//! verdict exists for the rule.
//!
//! The rows differ along what the rule generalises over: how many Config rules the template
//! declares, whether it declares the dependent remediation action beside them, which of the
//! deployed rules Config has produced a verdict for, and whether the deployment has settled
//! when the report is read.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    CONFORMANCE_PACK_STATE_CREATE_COMPLETE, CONFORMANCE_PACK_STATE_CREATE_IN_PROGRESS,
};

use crate::config_compliance_by_config_rule::record_results;
use crate::config_setup_and_rule_loop::Emulator;

/// The `ComplianceType` a pack's compliance read reports for a rule Config has produced no
/// evaluation result for, from
/// `smithy_query(query="shape", shape="ConformancePackComplianceType")`: the enum carries
/// `COMPLIANT`, `NON_COMPLIANT` and `INSUFFICIENT_DATA`.
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";
/// See [`INSUFFICIENT_DATA`].
const NON_COMPLIANT: &str = "NON_COMPLIANT";

/// The resource types a conformance pack template declares, from `PutConformancePack`'s own
/// model doc ("You can use a YAML template with two resource types: Config rule
/// (AWS::Config::ConfigRule) and remediation action
/// (AWS::Config::RemediationConfiguration)").
const CONFIG_RULE_TYPE: &str = "AWS::Config::ConfigRule";
/// See [`CONFIG_RULE_TYPE`].
const REMEDIATION_TYPE: &str = "AWS::Config::RemediationConfiguration";

/// How long a poll waits for the deployment the clock owes: many spans' worth of slack, not
/// a span the behaviour depends on.
const DEPLOYMENT_BUDGET: Duration = Duration::from_secs(30);

/// How long a poll waits between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// A YAML conformance pack template declaring one Config rule per name in `declared`, and —
/// where `remediate` says so — the remediation action that remediates the FIRST of them.
///
/// `Source` is what CloudFormation requires of an `AWS::Config::ConfigRule`, and
/// `S3_BUCKET_VERSIONING_ENABLED` is a Config managed rule identifier; `ConfigRuleName`,
/// `TargetType` and `TargetId` are what it requires of an
/// `AWS::Config::RemediationConfiguration`, which a MANUAL remediation (`Automatic: false`)
/// needs no assume role for.
fn template(declared: &[&str], remediate: bool) -> String {
    let mut body = String::from("Resources:\n");
    for (index, name) in declared.iter().enumerate() {
        body.push_str(&format!(
            "  Rule{index}:\n    Type: {CONFIG_RULE_TYPE}\n    Properties:\n      \
             ConfigRuleName: {name}\n      Source:\n        Owner: AWS\n        \
             SourceIdentifier: S3_BUCKET_VERSIONING_ENABLED\n"
        ));
    }
    if remediate {
        if let Some(first) = declared.first() {
            body.push_str(&format!(
                "  TheFix:\n    Type: {REMEDIATION_TYPE}\n    Properties:\n      \
                 ConfigRuleName: {first}\n      TargetType: SSM_DOCUMENT\n      TargetId: \
                 AWS-EnableS3BucketVersioning\n      Automatic: false\n"
            ));
        }
    }
    body
}

/// The `(ConfigRuleName, ComplianceType)` pairs the pack `pack` reports, in the order the
/// response carried them.
async fn reported(emulator: &Emulator, pack: &str) -> Vec<(String, String)> {
    let body = emulator
        .ok(
            "DescribeConformancePackCompliance",
            &json!({ "ConformancePackName": pack }),
        )
        .await;
    body["ConformancePackRuleComplianceList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
            (text(&entry["ConfigRuleName"]), text(&entry["ComplianceType"]))
        })
        .collect()
}

/// The `ConformancePackState` the pack `pack` reports, and the id Config assigned it.
async fn status(emulator: &Emulator, pack: &str) -> (String, String) {
    let body = emulator
        .ok(
            "DescribeConformancePackStatus",
            &json!({ "ConformancePackNames": [pack] }),
        )
        .await;
    let detail = &body["ConformancePackStatusDetails"][0];
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    (
        text(&detail["ConformancePackState"]),
        text(&detail["ConformancePackId"]),
    )
}

/// Wait until the pack's deployment has SETTLED at `CREATE_COMPLETE`, answering the pack id
/// — polling the state rather than sleeping a span.
async fn settled(case: &str, emulator: &Emulator, pack: &str) -> String {
    let deadline = Instant::now() + DEPLOYMENT_BUDGET;
    loop {
        let (state, id) = status(emulator, pack).await;
        if state == CONFORMANCE_PACK_STATE_CREATE_COMPLETE {
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the pack's deployment must settle at \
             {CONFORMANCE_PACK_STATE_CREATE_COMPLETE}, last read {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `pairs` as the report orders them: the deployed rules' own name ordering.
fn in_name_order(pairs: &[(String, &str)]) -> Vec<(String, String)> {
    let mut ordered: Vec<(String, String)> = pairs
        .iter()
        .map(|(name, compliance)| (name.clone(), compliance.to_string()))
        .collect();
    ordered.sort();
    ordered
}

/// One row: what the template declares, and how many of the deployed rules carry a verdict.
struct Row {
    case: &'static str,
    /// The `ConfigRuleName`s the template declares.
    declared: &'static [&'static str],
    /// Whether the template declares the dependent remediation action too.
    remediate: bool,
    /// How many of the deployed rules a verdict has been recorded for.
    evaluated: usize,
}

#[tokio::test]
async fn a_settled_pack_reports_every_rule_its_deployment_created() {
    let rows: [Row; 5] = [
        Row {
            case: "one rule, nothing evaluated",
            declared: &["manual-review"],
            remediate: false,
            evaluated: 0,
        },
        Row {
            case: "one rule and its remediation action, nothing evaluated",
            declared: &["manual-review"],
            remediate: true,
            evaluated: 0,
        },
        Row {
            case: "one rule and its remediation action, the rule evaluated",
            declared: &["manual-review"],
            remediate: true,
            evaluated: 1,
        },
        Row {
            case: "three rules, none evaluated",
            declared: &["alpha", "bravo", "charlie"],
            remediate: false,
            evaluated: 0,
        },
        Row {
            case: "three rules, one evaluated",
            declared: &["alpha", "bravo", "charlie"],
            remediate: true,
            evaluated: 1,
        },
    ];

    for row in rows {
        let Row {
            case,
            declared,
            remediate,
            evaluated,
        } = row;
        let emulator = Emulator::new();
        let pack = "deployed-pack";
        emulator
            .ok(
                "PutConformancePack",
                &json!({
                    "ConformancePackName": pack,
                    "TemplateBody": template(declared, remediate),
                }),
            )
            .await;

        // While the deployment is still running the pack has created no rule yet, so the
        // report is empty. Asserted against the state the SAME sequence of reads observed,
        // so a host on which the deployment has already settled asserts the settled rule
        // instead of failing on how fast it ran.
        let (state, _) = status(&emulator, pack).await;
        if state == CONFORMANCE_PACK_STATE_CREATE_IN_PROGRESS {
            let in_progress = reported(&emulator, pack).await;
            assert!(
                in_progress.is_empty(),
                "case {case:?}: a pack whose deployment has not finished has deployed no \
                 rule to report, got {in_progress:?}"
            );
        }

        // From the moment the deployment settles, every rule it created is an entry — under
        // the name the deployment gave it, which is what makes the rule discoverable.
        let id = settled(case, &emulator, pack).await;
        let deployed: Vec<String> = declared
            .iter()
            .map(|name| {
                service_com_amazonaws_configservice_starlingdoveservice::state::
                    conformance_pack_rule_name(name, &id)
            })
            .collect();
        for rule in deployed.iter().take(evaluated) {
            record_results(&emulator, rule, &[NON_COMPLIANT]);
        }
        let expected: Vec<(String, &str)> = deployed
            .iter()
            .enumerate()
            .map(|(index, rule)| {
                (
                    rule.clone(),
                    if index < evaluated {
                        NON_COMPLIANT
                    } else {
                        INSUFFICIENT_DATA
                    },
                )
            })
            .collect();
        let answered = reported(&emulator, pack).await;
        assert_eq!(
            answered,
            in_name_order(&expected),
            "case {case:?}: expected one entry per deployed rule ({expected:?}), got \
             {answered:?}"
        );

        // The report is a REPORT: reading it again answers the same, and the rules it names
        // are the Config rules the account holds.
        let again = reported(&emulator, pack).await;
        assert_eq!(
            again, answered,
            "case {case:?}: a second read must report the same rules, got {again:?}"
        );
        let rules = emulator.ok("DescribeConfigRules", &json!({})).await;
        let held: Vec<String> = rules["ConfigRules"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|rule| rule["ConfigRuleName"].as_str().unwrap_or_default().to_string())
            .collect();
        for rule in &deployed {
            assert!(
                held.contains(rule),
                "case {case:?}: the rule {rule:?} the report names must be a Config rule of \
                 this account, got {held:?}"
            );
        }
    }
}

/// A rule the pack deployed is reported BEFORE any verdict exists for it, which is what lets
/// a caller name it: the name the report carries is the one
/// `GetComplianceDetailsByConfigRule` answers about, and the verdict the pack then reports
/// for that rule is the one delivered against that same name.
#[tokio::test]
async fn the_reported_name_is_the_one_a_caller_drives_the_rule_by() {
    let case = "a pack-deployed rule driven by the name the report carries";
    let emulator = Emulator::new();
    let pack = "named-pack";
    emulator
        .ok(
            "PutConformancePack",
            &json!({
                "ConformancePackName": pack,
                "TemplateBody": template(&["manual-review"], true),
            }),
        )
        .await;
    settled(case, &emulator, pack).await;

    let reported_rules = reported(&emulator, pack).await;
    assert_eq!(
        reported_rules.len(),
        1,
        "case {case:?}: the pack should hold one rule, got {reported_rules:?}"
    );
    let (rule, compliance) = reported_rules[0].clone();
    assert_eq!(
        compliance, INSUFFICIENT_DATA,
        "case {case:?}: a rule no verdict places is reported at {INSUFFICIENT_DATA}, got \
         {compliance}"
    );

    // The name is a Config rule this account holds: its own compliance read answers about
    // it rather than refusing it as a rule that does not exist.
    let own = emulator
        .ok(
            "DescribeComplianceByConfigRule",
            &json!({ "ConfigRuleNames": [&rule] }),
        )
        .await;
    assert_eq!(
        own["ComplianceByConfigRules"][0]["ConfigRuleName"].as_str(),
        Some(rule.as_str()),
        "case {case:?}: the reported name must be the rule's own, got {own}"
    );

    // A verdict delivered against that name is what the pack then reports for it.
    record_results(&emulator, &rule, &[NON_COMPLIANT]);
    let after = reported(&emulator, pack).await;
    assert_eq!(
        after,
        vec![(rule.clone(), NON_COMPLIANT.to_string())],
        "case {case:?}: the pack must report the verdict delivered for {rule:?}, got {after:?}"
    );
}
