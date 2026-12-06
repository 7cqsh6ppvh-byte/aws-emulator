// SPDX-License-Identifier: CC0-1.0

//! The names Config gives the Config rules a conformance pack deploys.
//!
//! The rule pinned here: the name Config generates for a rule a conformance pack deploys
//! is the name the template declared, suffixed WHOLE with the pack's own id — which is what
//! keeps two packs declaring one rule name from deploying over each other — and it stays
//! within the bound the compliance reads take a rule name as (`StringWithCharLimit64`), so
//! the rule a pack deployed is addressable through every one of them: the declared name is
//! carried as far as that bound leaves room for beside the suffix. The name a template
//! DECLARES still has to be one a Config rule may carry (`ConfigRuleName`'s 128 characters,
//! `smithy_query(query="shape", shape="ConfigRuleName")`); a template declaring a longer one
//! declares a rule the deployment cannot create, so the pack's deployment fails rather than
//! creating it.
//!
//! Every case drives the emulator the way a client does — an `awsJson1_1` `POST /`
//! through the same `MultiServiceRouter` the production router builds, using the
//! `Emulator` harness `config_setup_and_rule_loop` defines — over a TABLE of declared
//! rule names rather than one recorded template: the rows differ along the LENGTH of the
//! declared name, from a short one through the longest that fits whole beside the suffix and
//! one past it to one far past the published ceiling, and along the length the pack NAME
//! contributes.

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    CONFORMANCE_PACK_STATE_CREATE_FAILED, GENERATED_CONFIG_RULE_NAME_MAX_LENGTH,
};

use crate::config_setup_and_rule_loop::Emulator;
use crate::conformance_pack_type_and_stack_identity::settled;

/// The resource type a conformance pack template declares a Config rule as, from
/// `PutConformancePack`'s own model doc.
const CONFIG_RULE_TYPE: &str = "AWS::Config::ConfigRule";

/// A Config managed rule identifier a declared rule's `Source` names; the process check
/// is the managed rule whose evaluations are delivered from outside Config.
const PROCESS_CHECK: &str = "AWS_CONFIG_PROCESS_CHECK";

/// The most characters a rule name the COMPLIANCE reads can address may carry:
/// `GetComplianceDetailsByConfigRule$ConfigRuleName` takes it as a
/// `StringWithCharLimit64` (`smithy_query(query="shape", shape="StringWithCharLimit64")`).
const COMPLIANCE_READ_NAME_MAX: usize = 64;

/// A conformance pack template declaring one Config rule named `rule_name`.
fn rule_template(rule_name: &str) -> String {
    format!(
        "Resources:\n  OnlyRule:\n    Type: {CONFIG_RULE_TYPE}\n    Properties:\n      \
         ConfigRuleName: {rule_name}\n      Source:\n        Owner: AWS\n        \
         SourceIdentifier: {PROCESS_CHECK}\n"
    )
}

/// The names of every Config rule this account holds.
///
/// `pub(crate)` because every suite about what a pack's deployment CREATED reads the
/// account's rules the same way (`conformance_pack_deployment_outcome` is the other one).
pub(crate) async fn rule_names(case: &str, emulator: &Emulator) -> Vec<String> {
    let body = emulator.ok("DescribeConfigRules", &json!({})).await;
    body["ConfigRules"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected ConfigRules, got {body}"))
        .iter()
        .map(|rule| {
            rule["ConfigRuleName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a rule carries a name, got {rule}"))
                .to_string()
        })
        .collect()
}

/// The id Config assigned the pack `name`, read from the status of its SETTLED
/// deployment, and that status entry.
///
/// The wait is the CONDITION the deployment settling is, polled by the one helper every
/// suite that waits for a deployment uses, so no case here depends on how fast the host
/// runs.
async fn pack_status(case: &str, emulator: &Emulator, name: &str) -> (String, Value) {
    let detail = settled(case, emulator, name).await;
    let id = detail["ConformancePackId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the pack id, got {detail}"))
        .to_string();
    (id, detail)
}

#[tokio::test]
async fn a_pack_deployed_rule_name_is_the_declared_name_and_the_packs_own_id() {
    // (case, the pack's name, the rule name the template declares). The rows differ
    // along the length of the declared name — including the longest that still fits
    // whole beside the generated suffix, one past it, one at the published ceiling on a
    // Config rule's name and one far past it — and along the pack name's own length.
    let cases: [(&str, &str, String); 7] = [
        ("a short declared name", "pack", "versioning".to_string()),
        (
            "the recorded process-check shape",
            "sim2real-pack",
            "sim2real-process-check-776e61f4bb8d".to_string(),
        ),
        (
            "a declared name at the longest that fits whole",
            "pack",
            "d".repeat(COMPLIANCE_READ_NAME_MAX - 26),
        ),
        (
            "one character past what fits whole",
            "pack",
            "e".repeat(COMPLIANCE_READ_NAME_MAX - 25),
        ),
        (
            "a declared name at the published ceiling itself",
            "pack",
            "f".repeat(GENERATED_CONFIG_RULE_NAME_MAX_LENGTH),
        ),
        (
            "a declared name past the published ceiling",
            "pack",
            "g".repeat(GENERATED_CONFIG_RULE_NAME_MAX_LENGTH + 1),
        ),
        (
            "a long pack name, which the rule name does not carry",
            &"h".repeat(200),
            "short-rule".to_string(),
        ),
    ];

    for (case, pack, declared) in cases {
        let emulator = Emulator::new();
        emulator
            .ok(
                "PutConformancePack",
                &json!({
                    "ConformancePackName": pack,
                    "TemplateBody": rule_template(&declared),
                }),
            )
            .await;

        let (id, detail) = pack_status(case, &emulator, pack).await;
        let names = rule_names(case, &emulator).await;
        // Whether the pack could deploy this rule at all follows the RULE: the name the
        // TEMPLATE declares has to be one a Config rule may carry.
        let declarable = declared.chars().count() <= GENERATED_CONFIG_RULE_NAME_MAX_LENGTH;
        // The name Config gives it: the declared name as far as the compliance reads' bound
        // leaves room for beside the suffix, then the pack's id whole.
        let suffix = format!("-{id}");
        let room = COMPLIANCE_READ_NAME_MAX - suffix.chars().count();
        let generated = format!(
            "{}{suffix}",
            declared.chars().take(room).collect::<String>()
        );

        if !declarable {
            // A rule the deployment cannot name is a rule it cannot create: nothing is
            // deployed, and the pack reports the failure.
            assert!(
                names.is_empty(),
                "case {case:?}: a declared name past the published ceiling deploys no rule, \
                 got {names:?}"
            );
            assert_eq!(
                detail["ConformancePackState"].as_str(),
                Some(CONFORMANCE_PACK_STATE_CREATE_FAILED),
                "case {case:?}: expected {CONFORMANCE_PACK_STATE_CREATE_FAILED}, got {detail}"
            );
            assert!(
                detail["ConformancePackStatusReason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains(declared.as_str())),
                "case {case:?}: the failure names the rule the template declared, got {detail}"
            );
            assert!(
                detail.get("StackArn").is_none(),
                "case {case:?}: a deployment that created no stack reports no StackArn, got \
                 {detail}"
            );
            continue;
        }

        let [deployed] = names.as_slice() else {
            panic!("case {case:?}: expected exactly the pack's one rule, got {names:?}");
        };

        // The generated name is one every compliance read of this API can be asked about...
        assert!(
            deployed.chars().count() <= COMPLIANCE_READ_NAME_MAX,
            "case {case:?}: expected a name of at most {COMPLIANCE_READ_NAME_MAX} \
             characters, got {} in {deployed:?}",
            deployed.chars().count()
        );
        // ... it opens with the name the template declared, so the rule is identifiable as
        // the one that template asked for, and it carries the pack's own id whole, so it is
        // identifiable as that pack's.
        assert_eq!(
            deployed, &generated,
            "case {case:?}: expected the declared name fitted beside the pack id {id:?}, got \
             {deployed:?}"
        );

        // A rule a pack deployed is addressable through the compliance read whose own member
        // bounds a rule name: the name the deployment generated is one it accepts.
        let details = emulator
            .ok(
                "GetComplianceDetailsByConfigRule",
                &json!({ "ConfigRuleName": deployed }),
            )
            .await;
        assert!(
            details["EvaluationResults"].is_array(),
            "case {case:?}: expected the compliance read of {deployed:?} to be served, got \
             {details}"
        );
    }
}

#[tokio::test]
async fn two_packs_declaring_one_rule_name_deploy_two_rules() {
    // The suffix is what distinguishes them, so one pack's rule may not land on
    // another's. Each deployment is waited for as the CONDITION it is.
    let emulator = Emulator::new();
    let mut ids = Vec::new();
    for pack in ["first-pack", "second-pack"] {
        emulator
            .ok(
                "PutConformancePack",
                &json!({
                    "ConformancePackName": pack,
                    "TemplateBody": rule_template("shared-rule-name"),
                }),
            )
            .await;
        let (id, _) = pack_status("two packs", &emulator, pack).await;
        ids.push(id);
    }

    let names = rule_names("two packs", &emulator).await;
    assert_eq!(
        names.len(),
        2,
        "two packs declaring one rule name deploy two rules, got {names:?}"
    );
    for id in ids {
        assert!(
            names.iter().any(|name| name.ends_with(&format!("-{id}"))),
            "each pack holds its own rule, got {names:?} for the pack id {id:?}"
        );
    }
}
