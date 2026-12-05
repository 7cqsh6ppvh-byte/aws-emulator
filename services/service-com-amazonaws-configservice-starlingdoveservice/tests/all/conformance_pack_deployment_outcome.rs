// SPDX-License-Identifier: CC0-1.0

//! What `DescribeConformancePackStatus` reports for a deployment whose member Config
//! rules Config could not NAME, end to end over the wire.
//!
//! The rule pinned here: a conformance pack's deployment creates the Config rules its
//! template declares under the names Config gives a pack's rules — the declared name
//! suffixed with the pack's own id — and a Config rule a pack deploys is named by at
//! most the characters the member that names a Config rule allows (`ConfigRuleName`,
//! `@length(min: 1, max: 128)`). A declared name that leaves no room for that suffix
//! therefore names a rule the deployment cannot create, so the deployment is not performed:
//! the pack settles in the modelled `CREATE_FAILED` state carrying the reason it failed for,
//! with no CloudFormation stack and none of the template's rules created — and the same pack
//! redeployed from a template Config CAN name completes and is given a stack.
//!
//! The rows differ along the LENGTH of the declared rule name, measured against the bound
//! the service publishes rather than against a literal: the longest that fits beside the
//! suffix, one character past it, and one far past it, plus how many rules the template
//! declares and which of them is the long one. Every case drives the emulator the way a
//! client does — an `awsJson1_1` `POST /` through the same `MultiServiceRouter` the
//! production router builds — using the `Emulator` harness `config_setup_and_rule_loop`
//! defines.

use serde_json::json;
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    conformance_pack_rule_name, CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
    CONFORMANCE_PACK_STATE_CREATE_FAILED, CONFORMANCE_PACK_TYPE_CUSTOM,
    GENERATED_CONFIG_RULE_NAME_MAX_LENGTH,
};

use crate::config_setup_and_rule_loop::{with_verdicts, Emulator};
use crate::conformance_pack_compliance::template;
use crate::conformance_pack_rule_names::rule_names;
use crate::conformance_pack_type_and_stack_identity::settled;

/// The characters the pack id Config assigns contributes to a deployed rule's name: the
/// separator plus the id itself, read from the service's own naming so the rows below
/// cannot drift from it.
fn suffix_width(pack_id: &str) -> usize {
    conformance_pack_rule_name("", pack_id).chars().count()
}

/// The most characters a rule name the pack's own COMPLIANCE reads can address may carry:
/// `ConformancePackComplianceFilters$ConfigRuleNames` and
/// `GetComplianceDetailsByConfigRule$ConfigRuleName` take a rule name as a
/// `StringWithCharLimit64` (`smithy_query(query="shape", shape="StringWithCharLimit64")`).
/// It bounds those READS, not what a deployment may name.
const COMPLIANCE_READ_NAME_MAX: usize = 64;

/// The template of the rows below: one Config rule per declared name, built by the ONE
/// conformance pack template builder this crate's suites share
/// ([`crate::conformance_pack_compliance::template`]).
fn template_of(declared: &[String]) -> String {
    let names: Vec<&str> = declared.iter().map(String::as_str).collect();
    template(&names)
}

/// One row: the case, and how long each declared rule name is RELATIVE to the room the
/// pack's suffix leaves under the published bound (0 is the longest that fits, 1 is one
/// character past it).
type Row = (&'static str, Vec<i64>);

/// The deployments this suite reads back.
fn rows() -> Vec<Row> {
    vec![
        ("one rule at the longest name that fits", vec![0]),
        ("one rule one character past what fits", vec![1]),
        ("one rule far past what fits", vec![40]),
        ("two rules, both of which fit", vec![0, -10]),
        ("two rules, the second of which does not", vec![-10, 2]),
        ("two rules, the first of which does not", vec![3, -20]),
    ]
}

#[tokio::test]
async fn a_pack_whose_rule_config_cannot_name_settles_in_the_failed_state() {
    for (case, widths) in rows() {
        let emulator = Emulator::new();
        // The names below are built against the room the pack's id leaves under the
        // bound, and an id is only known once Config has assigned one — every id it
        // assigns a pack is drawn at the same width, so the room is read from a pack of
        // this account deployed first, and the pack under test is then deployed ONCE,
        // from the template that case is about.
        let probe = "width-probe-pack";
        emulator
            .ok(
                "PutConformancePack",
                &json!({
                    "ConformancePackName": probe,
                    "TemplateBody": template(&["probe-rule"]),
                }),
            )
            .await;
        let probed = settled(case, &emulator, probe).await;
        let probe_id = probed["ConformancePackId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected the pack id, got {probed}"))
            .to_string();
        assert_eq!(
            probed["ConformancePackState"].as_str(),
            Some(CONFORMANCE_PACK_STATE_CREATE_COMPLETE),
            "case {case:?}: a template Config can name deploys, got {probed}"
        );
        let standing = conformance_pack_rule_name("probe-rule", &probe_id);

        let room = GENERATED_CONFIG_RULE_NAME_MAX_LENGTH - suffix_width(&probe_id);
        let declared: Vec<String> = widths
            .iter()
            .enumerate()
            .map(|(index, offset)| {
                let width = usize::try_from(i64::try_from(room).unwrap_or_default() + offset)
                    .unwrap_or_default();
                // Each name is distinct, so two rules of one template cannot collide.
                let letter = char::from(b'a' + u8::try_from(index).unwrap_or_default());
                letter.to_string().repeat(width)
            })
            .collect();

        let pack = "outcome-pack";
        emulator
            .ok(
                "PutConformancePack",
                &json!({
                    "ConformancePackName": pack,
                    "TemplateBody": template_of(&declared),
                }),
            )
            .await;
        let detail = settled(case, &emulator, pack).await;
        let pack_id = detail["ConformancePackId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected the pack id, got {detail}"))
            .to_string();
        let too_long: Vec<&String> = declared
            .iter()
            .filter(|name| {
                conformance_pack_rule_name(name, &pack_id).chars().count()
                    > GENERATED_CONFIG_RULE_NAME_MAX_LENGTH
            })
            .collect();
        let names = rule_names(case, &emulator).await;

        if too_long.is_empty() {
            assert_eq!(
                detail["ConformancePackState"].as_str(),
                Some(CONFORMANCE_PACK_STATE_CREATE_COMPLETE),
                "case {case:?}: a deployment Config can name completes, got {detail}"
            );
            assert!(
                detail["ConformancePackStatusReason"].is_null(),
                "case {case:?}: a deployment that succeeded carries no failure reason, got \
                 {detail}"
            );
            assert!(
                detail["StackArn"].as_str().is_some(),
                "case {case:?}: a deployment that was performed created a stack, got {detail}"
            );
            // The rules it created carry the names the template declared, WHOLE.
            let mut expected: Vec<String> = declared
                .iter()
                .map(|name| conformance_pack_rule_name(name, &pack_id))
                .collect();
            expected.push(standing.clone());
            expected.sort();
            let mut reported = names.clone();
            reported.sort();
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the declared rules under the names Config gives a \
                 pack's rules, got {names:?}"
            );
            continue;
        }

        // A rule the deployment cannot NAME is a rule it cannot create, so the pack
        // settles in the failed state with the reason, and the deployment created
        // nothing: neither a stack nor any of the template's rules.
        assert_eq!(
            detail["ConformancePackState"].as_str(),
            Some(CONFORMANCE_PACK_STATE_CREATE_FAILED),
            "case {case:?}: a deployment Config cannot name is \
             {CONFORMANCE_PACK_STATE_CREATE_FAILED}, got {detail}"
        );
        let reason = detail["ConformancePackStatusReason"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a failure reason, got {detail}"));
        assert!(
            too_long.iter().any(|name| reason.contains(name.as_str())),
            "case {case:?}: the reason names a rule the template declared that cannot be \
             named, got {reason:?}"
        );
        assert!(
            detail.get("StackArn").is_none(),
            "case {case:?}: a deployment that created no stack reports no StackArn member at \
             all, got {detail}"
        );
        // The workflow itself FINISHED — it settled at the failure — so the instant it
        // finished at is reported beside the state that says what it settled to.
        assert!(
            !detail["LastUpdateCompletedTime"].is_null(),
            "case {case:?}: a deployment that settled reports when its workflow finished, got \
             {detail}"
        );
        // The pack is still reported as the account's own pack, in every other respect.
        assert_eq!(
            detail["Type"].as_str(),
            Some(CONFORMANCE_PACK_TYPE_CUSTOM),
            "case {case:?}: the failed pack is still the account's own, got {detail}"
        );
        assert!(
            detail["LastUpdateRequestedTime"].is_number(),
            "case {case:?}: the failed pack reports when its deployment was requested, got \
             {detail}"
        );
        // Nothing of the failed template was created: the account holds only the rule the
        // pack that DID deploy created.
        assert_eq!(
            names,
            vec![standing.clone()],
            "case {case:?}: a deployment that failed creates no Config rule, got {names:?}"
        );

        // And the same pack redeployed from a template Config CAN name completes — the
        // deployment that is performed is also what gives the pack its stack.
        emulator
            .ok(
                "PutConformancePack",
                &json!({
                    "ConformancePackName": pack,
                    "TemplateBody": template(&["short-rule"]),
                }),
            )
            .await;
        let redeployed = settled(case, &emulator, pack).await;
        assert_eq!(
            redeployed["ConformancePackState"].as_str(),
            Some(CONFORMANCE_PACK_STATE_CREATE_COMPLETE),
            "case {case:?}: the redeploy Config can name completes, got {redeployed}"
        );
        assert!(
            redeployed["ConformancePackStatusReason"].is_null(),
            "case {case:?}: the reason of the deployment that failed is gone, got {redeployed}"
        );
        assert!(
            redeployed["StackArn"].as_str().is_some(),
            "case {case:?}: the deployment that was performed created the stack, got \
             {redeployed}"
        );
        let mut after = rule_names(case, &emulator).await;
        after.sort();
        let mut expected = vec![
            standing.clone(),
            conformance_pack_rule_name("short-rule", &pack_id),
        ];
        expected.sort();
        assert_eq!(
            after, expected,
            "case {case:?}: the redeploy created the rule its template declared, got {after:?}"
        );
    }
}

#[tokio::test]
async fn the_longest_name_the_pack_compliance_read_accepts_is_readable_through_it() {
    // A pack-deployed rule whose generated name fits the bound the pack's own compliance
    // read takes a rule name as (`StringWithCharLimit64`) is read back through it BY that
    // name: the deployment may name a rule up to the 128 a `ConfigRuleName` allows, and a
    // name inside the read's own bound is addressable there.
    let case = "the longest declared name the pack compliance read accepts";
    let emulator = Emulator::new();
    let pack = "longest-name-pack";
    emulator
        .ok(
            "PutConformancePack",
            &json!({
                "ConformancePackName": pack,
                "TemplateBody": template(&["seed-rule"]),
            }),
        )
        .await;
    let seeded = settled(case, &emulator, pack).await;
    let pack_id = seeded["ConformancePackId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the pack id, got {seeded}"))
        .to_string();

    let declared = "z".repeat(COMPLIANCE_READ_NAME_MAX - suffix_width(&pack_id));
    emulator
        .ok(
            "PutConformancePack",
            &json!({
                "ConformancePackName": pack,
                "TemplateBody": template(&[declared.as_str()]),
            }),
        )
        .await;
    let detail = settled(case, &emulator, pack).await;
    assert_eq!(
        detail["ConformancePackState"].as_str(),
        Some(CONFORMANCE_PACK_STATE_CREATE_COMPLETE),
        "case {case:?}: the longest name that fits deploys, got {detail}"
    );

    let deployed = conformance_pack_rule_name(&declared, &pack_id);
    assert_eq!(
        deployed.chars().count(),
        COMPLIANCE_READ_NAME_MAX,
        "case {case:?}: expected the generated name at the bound, got {deployed:?}"
    );

    // The pack's own compliance read reports that rule BY THAT NAME: the verdict the
    // rule found is recorded for it, and the read is filtered by the generated name,
    // which is the member with the tightest published bound on a pack rule's name.
    with_verdicts(
        &emulator,
        &deployed,
        NON_COMPLIANT,
        &[("AWS::S3::Bucket".to_string(), "a-bucket".to_string())],
    );
    let compliance = emulator
        .ok(
            "DescribeConformancePackCompliance",
            &json!({
                "ConformancePackName": pack,
                "Filters": { "ConfigRuleNames": [&deployed] },
            }),
        )
        .await;
    assert_eq!(
        compliance["ConformancePackRuleComplianceList"],
        json!([{ "ConfigRuleName": &deployed, "ComplianceType": NON_COMPLIANT }]),
        "case {case:?}: expected the pack's compliance read to report {deployed:?}, got \
         {compliance}"
    );
}

/// A `ConformancePackComplianceType` a pack's compliance read reports, from
/// `smithy_query(query="shape", shape="ConformancePackComplianceType")`: `COMPLIANT`,
/// `NON_COMPLIANT`, `INSUFFICIENT_DATA`.
const NON_COMPLIANT: &str = "NON_COMPLIANT";
