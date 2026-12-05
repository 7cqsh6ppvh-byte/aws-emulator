// SPDX-License-Identifier: CC0-1.0

//! When `DescribeConformancePackStatus` reports that a pack's deployment workflow
//! COMPLETED, end to end over the wire.
//!
//! The rule pinned here: a conformance pack's status detail reports
//! `LastUpdateCompletedTime` for a pack whose last creation-or-update workflow has
//! FINISHED — whatever that workflow settled to, the deployment it performed or the
//! failure it could not get past — and withholds the member only from a pack none of
//! whose workflows has finished yet. The instant reported is the one that workflow was
//! over at, so it is at or after the `LastUpdateRequestedTime` of the request that
//! started it, it does not move between reads, and a workflow a later call re-requests
//! keeps the instant the one before it finished at until it finishes itself — which is
//! what lets a client tell a finished workflow from a re-requested one by comparing the
//! two instants.
//!
//! The rows differ along what the rule generalises over: WHAT the workflow settles to and
//! why — a deployment Config performs, one whose declared rule it cannot name, one whose
//! declared rule the account could not create, and one whose rules would take the account
//! past this Region's Config rules quota — and along how many rules the template
//! declares. Every case drives the emulator the way a client does: an `awsJson1_1`
//! `POST /` through the same `MultiServiceRouter` the production router builds, using the
//! `Emulator` harness `config_setup_and_rule_loop` defines.

use std::time::{Duration, Instant};

use serde_json::Value;
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    CONFIG_RULES_QUOTA, CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
    CONFORMANCE_PACK_STATE_CREATE_FAILED, CONFORMANCE_PACK_STATE_CREATE_IN_PROGRESS,
    GENERATED_CONFIG_RULE_NAME_MAX_LENGTH,
};

use crate::config_setup_and_rule_loop::Emulator;
use crate::conformance_pack_type_and_stack_identity::{settled, status};
use crate::conformance_packs::{both_dimensions_template, pack_from_body, rules_template};

/// How long a workflow is given to finish before the test gives up on it: far more than
/// the span the service owes one, so no case here depends on how fast the host runs.
const FINISH_DEADLINE: Duration = Duration::from_secs(30);

/// How often the pack's status is looked at again while a workflow is still running.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// One row: the case, the pack's name, the template it is deployed from, and the state
/// its workflow settles at.
type Row = (&'static str, &'static str, String, &'static str);

/// The workflows this suite reads back, one per way a deployment settles.
fn rows() -> Vec<Row> {
    vec![
        (
            "a deployment of one rule that is performed",
            "finished-complete",
            template(&["only-rule"]),
            CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
        ),
        (
            "a deployment of three rules that is performed",
            "finished-complete-three",
            template(&["first-rule", "second-rule", "third-rule"]),
            CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
        ),
        (
            "a deployment whose declared rule Config cannot name",
            "finished-unnameable",
            // The declared name alone fills the published bound on a Config rule's name,
            // so no room is left for the suffix Config gives a pack's rule, whatever id
            // the pack is assigned.
            template(&["n".repeat(GENERATED_CONFIG_RULE_NAME_MAX_LENGTH)]),
            CONFORMANCE_PACK_STATE_CREATE_FAILED,
        ),
        (
            "a deployment whose declared rule the account cannot create",
            "finished-unusable",
            both_dimensions_template("both-dimensions-rule"),
            CONFORMANCE_PACK_STATE_CREATE_FAILED,
        ),
        (
            "a deployment whose rules would pass this Region's Config rules quota",
            "finished-past-quota",
            rules_template(CONFIG_RULES_QUOTA + 1),
            CONFORMANCE_PACK_STATE_CREATE_FAILED,
        ),
    ]
}

/// A template declaring one Config rule per name in `declared`, built by the ONE
/// conformance pack template builder this crate's suites share
/// ([`crate::conformance_pack_compliance::template`]), so a row may name its rules as
/// either borrowed or owned strings.
fn template(declared: &[impl AsRef<str>]) -> String {
    let names: Vec<&str> = declared.iter().map(AsRef::as_ref).collect();
    crate::conformance_pack_compliance::template(&names)
}

/// The instant a status detail reports its pack's last workflow finished at, where it
/// reports one.
fn completed_at(detail: &Value) -> Option<f64> {
    detail["LastUpdateCompletedTime"].as_f64()
}

/// The instant a status detail reports its pack's deployment was last requested at.
fn requested_at(case: &str, detail: &Value) -> f64 {
    detail["LastUpdateRequestedTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a LastUpdateRequestedTime, got {detail}"))
}

/// Look at the pack's status again until it reports a workflow that finished LATER than
/// `after`, and answer that status detail.
///
/// A CONDITION, polled: the span a workflow takes belongs to the service.
async fn finished_after(case: &str, emulator: &Emulator, name: &str, after: f64) -> Value {
    let give_up_at = Instant::now() + FINISH_DEADLINE;
    loop {
        let detail = status(case, emulator, name).await;
        if completed_at(&detail).is_some_and(|at| at > after) {
            return detail;
        }
        assert!(
            Instant::now() < give_up_at,
            "case {case:?}: no workflow of {name:?} finished after {after}, last status {detail}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

#[tokio::test]
async fn a_settled_workflow_reports_the_instant_it_finished_whatever_it_settled_to() {
    for (case, name, body, settles_at) in rows() {
        let emulator = Emulator::new();
        emulator
            .ok("PutConformancePack", &pack_from_body(name, &body))
            .await;

        // While the workflow is still running there is no finished workflow to report an
        // instant for — the pack has never had one — though the instant it was REQUESTED
        // at is reported from the call onwards.
        let in_flight = status(case, &emulator, name).await;
        if in_flight["ConformancePackState"].as_str() == Some(CONFORMANCE_PACK_STATE_CREATE_IN_PROGRESS)
        {
            assert!(
                in_flight.get("LastUpdateCompletedTime").is_none(),
                "case {case:?}: a pack no workflow of which has finished reports no \
                 LastUpdateCompletedTime member at all, got {in_flight}"
            );
            assert!(
                in_flight["LastUpdateRequestedTime"].is_number(),
                "case {case:?}: the instant the deployment was requested at is reported from \
                 the call onwards, got {in_flight}"
            );
        }

        let detail = settled(case, &emulator, name).await;
        assert_eq!(
            detail["ConformancePackState"].as_str(),
            Some(settles_at),
            "case {case:?}: expected the workflow to settle at {settles_at}, got {detail}"
        );
        let requested = requested_at(case, &detail);
        let completed = completed_at(&detail).unwrap_or_else(|| {
            panic!(
                "case {case:?}: a workflow that settled at {settles_at} has finished, so it \
                 reports when it finished, got {detail}"
            )
        });
        assert!(
            completed >= requested,
            "case {case:?}: expected a finish instant at or after the request's {requested}, \
             got {completed} in {detail}"
        );
        // What it settled TO is reported by the state and the reason, not by withholding
        // the instant it got there.
        let failed = settles_at == CONFORMANCE_PACK_STATE_CREATE_FAILED;
        assert_eq!(
            detail["ConformancePackStatusReason"].as_str().is_some(),
            failed,
            "case {case:?}: a failure reason is reported for exactly the workflow that \
             failed, got {detail}"
        );

        // The status read is a report: reading it again reports the same instant.
        let again = status(case, &emulator, name).await;
        assert_eq!(
            completed_at(&again),
            Some(completed),
            "case {case:?}: a second read must report the same finish instant, got {again}"
        );
    }
}

#[tokio::test]
async fn a_re_requested_workflow_keeps_the_instant_the_one_before_it_finished() {
    // Rows differ along what the FIRST workflow settled to and what the second one does,
    // so the instant is carried across a re-request in both directions.
    let redeployed: [(&str, String, &'static str, String, &'static str); 2] = [
        (
            "a performed deployment re-requested with a template Config cannot name",
            template(&["only-rule"]),
            CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
            template(&["r".repeat(GENERATED_CONFIG_RULE_NAME_MAX_LENGTH)]),
            CONFORMANCE_PACK_STATE_CREATE_FAILED,
        ),
        (
            "a failed deployment re-requested with a template it can perform",
            both_dimensions_template("both-dimensions-rule"),
            CONFORMANCE_PACK_STATE_CREATE_FAILED,
            template(&["second-rule"]),
            CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
        ),
    ];

    for (case, first, first_settles_at, second, second_settles_at) in redeployed {
        let emulator = Emulator::new();
        let name = "re-requested-pack";
        emulator
            .ok("PutConformancePack", &pack_from_body(name, &first))
            .await;
        let first_detail = settled(case, &emulator, name).await;
        assert_eq!(
            first_detail["ConformancePackState"].as_str(),
            Some(first_settles_at),
            "case {case:?}: expected the first workflow to settle at {first_settles_at}, got \
             {first_detail}"
        );
        let first_completed = completed_at(&first_detail).unwrap_or_else(|| {
            panic!("case {case:?}: the first workflow finished, got {first_detail}")
        });

        // The second call re-requests the workflow. Until it finishes, the instant the
        // pack reports is still the one the workflow before it finished at — which is
        // EARLIER than the instant this deployment was requested, the difference a client
        // reads a workflow still in flight from.
        emulator
            .ok("PutConformancePack", &pack_from_body(name, &second))
            .await;
        let in_flight = status(case, &emulator, name).await;
        if in_flight["ConformancePackState"].as_str() == Some(CONFORMANCE_PACK_STATE_CREATE_IN_PROGRESS)
        {
            assert_eq!(
                completed_at(&in_flight),
                Some(first_completed),
                "case {case:?}: a re-requested workflow keeps the instant the one before it \
                 finished at, got {in_flight}"
            );
            assert!(
                requested_at(case, &in_flight) > first_completed,
                "case {case:?}: expected the re-request to be later than the finish instant \
                 {first_completed} it still reports, got {in_flight}"
            );
        }

        let second_detail = finished_after(case, &emulator, name, first_completed).await;
        assert_eq!(
            second_detail["ConformancePackState"].as_str(),
            Some(second_settles_at),
            "case {case:?}: expected the second workflow to settle at {second_settles_at}, got \
             {second_detail}"
        );
        let second_completed = completed_at(&second_detail).unwrap_or_else(|| {
            panic!("case {case:?}: the second workflow finished, got {second_detail}")
        });
        assert!(
            second_completed > first_completed,
            "case {case:?}: expected the later workflow's finish instant to be after \
             {first_completed}, got {second_completed} in {second_detail}"
        );
    }
}
