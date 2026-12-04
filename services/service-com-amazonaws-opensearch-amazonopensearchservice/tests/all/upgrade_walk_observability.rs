// SPDX-License-Identifier: CC0-1.0

//! What a client that watches a SERVICE-MANAGED engine version upgrade observes, call by
//! call.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client sees.
//! The harness comes from [`super::domain_lifecycle`], the `UpgradeDomain` and
//! `GetUpgradeHistory` calls from [`super::upgrade_history`] and the `GetUpgradeStatus` call
//! from [`super::upgrade_status`]; this suite adds no second copy of any of them.
//!
//! The rule under test: the walk is the SERVICE's work — no call of the client advances it —
//! and every state of it is reachable by the next call that client issues. So a client that
//! starts an upgrade and then polls `GetUpgradeStatus` and NOTHING else reads each step the
//! run performs, in the order `UpgradeStep` declares them, never reads the walk go backwards,
//! and reaches the terminal `UPGRADE` step; the history then lists every one of those steps
//! and the domain reports the version the run named. A walk whose states were not each
//! reachable by a client's own calls would leave such a client reading one step and then
//! reading the run already over, with the steps in between unobservable.
//!
//! Asserted over a SET of inputs: three source releases, spanning both engines this service
//! runs and a crossing from one upgrade line into the next, each upgraded to the newest
//! target the service's OWN table offers it — so no row writes a version pairing by hand.
//! What each case waits for is the CONDITION the walk reaches, never a stretch of the clock.

use serde_json::Value;
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    compatible_target_versions, UPGRADE_STATUS_IN_PROGRESS, UPGRADE_STATUS_SUCCEEDED,
    UPGRADE_STEP_PRE_UPGRADE_CHECK, UPGRADE_STEP_SNAPSHOT, UPGRADE_STEP_UPGRADE,
};

use super::domain_lifecycle::{settled_domain, string_member, Emulator};
use super::upgrade_history::{entries, history, upgrade};
use super::upgrade_status::status;

/// The steps an upgrade performs, in the order it performs them: the whole value set
/// `UpgradeStep` declares (`smithy_query(query="shape",shape="UpgradeStep")`), as this
/// service's own constants.
const STEPS: [&str; 3] = [
    UPGRADE_STEP_PRE_UPGRADE_CHECK,
    UPGRADE_STEP_SNAPSHOT,
    UPGRADE_STEP_UPGRADE,
];

/// The statuses a step of a run that performed what it was asked for ends in: `UpgradeStatus`
/// admits `FAILED | IN_PROGRESS | SUCCEEDED | SUCCEEDED_WITH_ISSUES`, of which these two are
/// the terminal outcomes of a step that was performed.
const TERMINAL: [&str; 2] = [UPGRADE_STATUS_SUCCEEDED, "SUCCEEDED_WITH_ISSUES"];

/// The source releases the walk is driven from: the oldest release of the OpenSearch line, a
/// later release of another of its lines, and the last Elasticsearch release — whose upgrade
/// crosses into the OpenSearch line — so the rule is asserted over the engine and the line
/// rather than over one pairing.
const SOURCES: [&str; 3] = ["OpenSearch_1.0", "OpenSearch_2.11", "Elasticsearch_7.10"];

/// How long a client that watches the walk waits before it asks again, and how long it is
/// prepared to wait in all.
///
/// The gap is far under the span the service owes any step, so what a case observes is the
/// walk's own pace rather than where the next poll happened to land; the budget is a generous
/// multiple of the whole run, so a case that exhausts it has not merely been unlucky with
/// scheduling.
const POLL_GAP: std::time::Duration = std::time::Duration::from_millis(50);
const BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// Where a step sits in the order the run performs them, or `None` for a value that names no
/// step of the walk.
fn step_order(step: &str) -> Option<usize> {
    STEPS.iter().position(|named| *named == step)
}

/// Every `(UpgradeStep, StepStatus)` a client sees by polling `GetUpgradeStatus` — and
/// nothing else — until the run reports its terminal step, in the order it saw them.
///
/// The loop waits for the CONDITION the walk reaches rather than for a stretch of the clock,
/// and it issues no call but the status read: whatever carries the run forward is the
/// service's own.
async fn observed_walk(emulator: &Emulator, domain: &str, case: &str) -> Vec<(String, String)> {
    let deadline = std::time::Instant::now() + BUDGET;
    let mut seen: Vec<(String, String)> = Vec::new();
    loop {
        let answer = status(emulator, domain).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200 from every status poll, got {} with {:?}",
            answer.status, answer.body
        );
        let step = string_member(&answer.body, "UpgradeStep", case);
        let step_status = string_member(&answer.body, "StepStatus", case);
        if seen.last() != Some(&(step.clone(), step_status.clone())) {
            seen.push((step.clone(), step_status.clone()));
        }
        if step == UPGRADE_STEP_UPGRADE && TERMINAL.contains(&step_status.as_str()) {
            return seen;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case}: expected the walk to reach its terminal step within {BUDGET:?}, saw \
             {seen:?}"
        );
        tokio::time::sleep(POLL_GAP).await;
    }
}

/// RULE: a client that starts an upgrade and then polls ONLY `GetUpgradeStatus` reads every
/// step the run performs, in the order the model declares them and never backwards, and
/// reaches the terminal `UPGRADE` step; the history then lists those same steps terminal and
/// the domain reports the version the run named.
#[tokio::test]
async fn a_client_polling_only_the_status_reads_every_step_and_the_terminal_one() {
    let emulator = Emulator::new();

    for (index, source) in SOURCES.iter().enumerate() {
        // The target is the newest release the service's OWN upgrade table offers this
        // source, so no row writes a pairing by hand.
        let target = compatible_target_versions(source)
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("case {source}: expected the service to offer an upgrade"));
        let name = format!("upgrade-walk-{index}");
        let case = format!("an upgrade from {source} to {target}");

        let created = emulator
            .create(serde_json::json!({ "DomainName": &name, "EngineVersion": source }))
            .await;
        assert_eq!(
            created.status, 200,
            "case {case}: expected CreateDomain to answer 200, got {} with {:?}",
            created.status, created.body
        );
        settled_domain(&emulator, &name).await;

        let started = upgrade(&emulator, &name, &target, false).await;
        assert_eq!(
            started.status, 200,
            "case {case}: expected UpgradeDomain to answer 200, got {} with {:?}",
            started.status, started.body
        );
        assert!(
            !string_member(&started.body, "UpgradeId", &case).is_empty(),
            "case {case}: expected the run started to be identified, got {:?}",
            started.body
        );

        let walk = observed_walk(&emulator, &name, &case).await;

        // The call that FOLLOWS the start reads the run on its FIRST step, still in progress:
        // no step is instant, so the states the walk goes through are observable at all.
        assert_eq!(
            walk.first().map(|(step, step_status)| (
                step.as_str(),
                step_status.as_str()
            )),
            Some((UPGRADE_STEP_PRE_UPGRADE_CHECK, UPGRADE_STATUS_IN_PROGRESS)),
            "case {case}: expected the read after the start to report the first step in \
             progress, saw {walk:?}"
        );

        // Every step is reachable by a call of this client, in the order the model declares
        // them, and the walk never goes backwards.
        let mut reached: Vec<usize> = Vec::new();
        for (step, step_status) in &walk {
            let order = step_order(step).unwrap_or_else(|| {
                panic!("case {case}: expected a step of the walk, saw {step:?} in {walk:?}")
            });
            assert!(
                reached.last().is_none_or(|last| *last <= order),
                "case {case}: expected the walk never to go backwards, saw {walk:?}"
            );
            assert!(
                TERMINAL.contains(&step_status.as_str())
                    || step_status == UPGRADE_STATUS_IN_PROGRESS,
                "case {case}: expected every observation to report a modelled status, saw \
                 {step_status:?} in {walk:?}"
            );
            reached.push(order);
        }
        for (order, step) in STEPS.iter().enumerate() {
            assert!(
                reached.contains(&order),
                "case {case}: expected the client's own polls to reach the {step} step, saw \
                 {walk:?}"
            );
        }
        assert_eq!(
            walk.last().map(|(step, step_status)| (
                step.as_str(),
                step_status.as_str()
            )),
            Some((UPGRADE_STEP_UPGRADE, UPGRADE_STATUS_SUCCEEDED)),
            "case {case}: expected the walk to end on the upgrade step, succeeded, saw {walk:?}"
        );

        // The history lists the same steps, every one of them terminal, and the domain runs
        // the version the run named.
        let page = entries(&history(&emulator, &name, "").await, &case);
        let newest = page
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case}: expected the history to carry the run"));
        let listed: Vec<(String, String)> = newest["StepsList"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|entry| {
                (
                    entry["UpgradeStep"].as_str().unwrap_or_default().to_string(),
                    entry["UpgradeStepStatus"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            STEPS
                .iter()
                .map(|step| ((*step).to_string(), UPGRADE_STATUS_SUCCEEDED.to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case}: expected the history to list every step the run performed, got \
             {newest:?}"
        );
        assert_eq!(
            newest["UpgradeStatus"].as_str(),
            Some(UPGRADE_STATUS_SUCCEEDED),
            "case {case}: expected the newest history entry to report the run terminal, got \
             {newest:?}"
        );

        let landed: Value = emulator.describe(&name).await.body["DomainStatus"].clone();
        assert_eq!(
            string_member(&landed, "EngineVersion", &case),
            target,
            "case {case}: expected the domain on the version the upgrade named, got {landed:?}"
        );
        assert_eq!(
            landed["UpgradeProcessing"].as_bool(),
            Some(false),
            "case {case}: expected no upgrade in flight once the run is terminal, got {landed:?}"
        );
    }
}
