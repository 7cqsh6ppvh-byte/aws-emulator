// SPDX-License-Identifier: CC0-1.0

//! Wave membership as an INVARIANT, over DRAWN sequences of `AssociateApplications` and
//! `DisassociateApplications` calls.
//!
//! THE RULE UNDER TEST: wave membership is a single-valued property of the APPLICATION
//! record, so the state any sequence of membership calls leaves is exactly the fold of
//! that sequence — associating records the named wave on every application the call names
//! (taking it out of whatever wave held it), disassociating clears it on exactly the named
//! applications that wave holds, and repeating a call changes nothing — and every reader
//! of membership agrees with that fold: the application's own `waveID`, the
//! `waveIDs` filter that selects a wave's applications, and the `totalApplications` the
//! wave counts.
//!
//! The table in `wave_application_membership.rs` pins the rule on hand-picked rows; this
//! suite pins it as an invariant, so the ORDER and the INTERLEAVING of the calls are drawn
//! rather than chosen: each case is a sequence of steps, each step an operation, a wave out
//! of a small pool and a drawn list of applications (repeats allowed, so one list may name
//! the same application twice). The expected state is computed from the drawn sequence by
//! the rule above, never read back off the emulator, and the disjointness of the waves'
//! member sets is asserted on top of it: an application the emulator placed in two waves at
//! once would show up as more memberships listed than applications placed.
//!
//! The generator is `proptest`, seeded from a constant that every assertion names, so a
//! failure is reproducible and nothing is written to disk (failure persistence is off).
//! Every call goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives; the harness (`Mgn`) and the
//! readers are the ones `application_lifecycle.rs` and `wave_application_membership.rs`
//! define.

use std::collections::BTreeMap;

use serde_json::json;

use crate::application_lifecycle::Mgn;
use crate::wave_application_membership::{
    associate, create_application, create_wave, disassociate, last_modified, total_applications,
    wave_of,
};

/// The status `ListApplications` and `ListWaves` answer.
const LIST_STATUS: u16 = 200;

/// How many waves a drawn sequence may move applications between. Three is the smallest
/// pool in which a move can leave a wave, enter another and still leave one bystander wave
/// that must stay empty.
const WAVES: usize = 3;

/// How many applications the account holds in a drawn case. Four is enough for a drawn list
/// to name a strict subset, the whole set, or one application twice.
const APPLICATIONS: usize = 4;

/// The longest `applicationIDs` list a drawn step names — well inside the modelled
/// `@length` 1..50 (`smithy_query(query="operation",operation="AssociateApplications")`),
/// whose bounds the table suite already pins.
const MAX_NAMED: usize = 4;

/// The longest drawn sequence of membership calls.
const MAX_STEPS: usize = 3;

/// How many sequences are drawn. Bounded: each step drives one membership call and then
/// reads the state back through every reader of it.
const DRAWN_SEQUENCES: usize = 8;

/// The generator's seed, 32 bytes, named by every assertion so a failure is reproducible.
const SEQUENCE_SEED: &str = "mgn-wave-membership-invariant-00";

/// A drawn step: which membership operation, which wave of the pool, and which applications
/// (by index into the pool, repeats allowed) the call names.
type Step = (Operation, usize, Vec<usize>);

/// The two membership operations one step may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    Associate,
    Disassociate,
}

impl Operation {
    /// The operation's name, for the case label.
    fn name(self) -> &'static str {
        match self {
            Self::Associate => "AssociateApplications",
            Self::Disassociate => "DisassociateApplications",
        }
    }
}

/// The drawn sequences. Nothing is written to disk — failure persistence is off and a drawn
/// case is a plain vector of indices.
fn drawn_sequences() -> Vec<Vec<Step>> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        SEQUENCE_SEED.len(),
        32,
        "seed {SEQUENCE_SEED:?}: the generator's seed is 32 bytes, got {}",
        SEQUENCE_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The case count is this function's own, which draws one value tree per case;
            // what this configuration contributes is that no failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, SEQUENCE_SEED.as_bytes()),
    );

    let operations = vec![Operation::Associate, Operation::Disassociate];
    let wave_indices: Vec<usize> = (0..WAVES).collect();
    let application_indices: Vec<usize> = (0..APPLICATIONS).collect();
    let step = (
        proptest::sample::select(operations),
        proptest::sample::select(wave_indices),
        // With repetition, so a drawn list may name one application more than once — one
        // application is named, however many times the list says.
        proptest::collection::vec(
            proptest::sample::select(application_indices),
            1..=MAX_NAMED,
        ),
    );
    let strategy = proptest::collection::vec(step, 1..=MAX_STEPS);
    (0..DRAWN_SEQUENCES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {SEQUENCE_SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

/// The `applicationID`s the wave holds, as the `waveIDs` filter selects them, sorted.
async fn applications_of_wave(mgn: &Mgn, case: &str, wave_id: &str) -> Vec<String> {
    let (status, listed) = mgn
        .call(
            "ListApplications",
            &json!({"filters": {"waveIDs": [wave_id]}}),
        )
        .await;
    assert_eq!(
        status, LIST_STATUS,
        "case {case:?}: ListApplications expected {LIST_STATUS}, got {status} with {listed:?}"
    );
    let mut ids: Vec<String> = listed["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item["applicationID"].as_str().map(ToString::to_string))
        .collect();
    ids.sort();
    ids
}

/// Assert every reader of membership reports the `expected` fold: each application's own
/// `waveID`, each wave's selected applications and each wave's `totalApplications`, plus the
/// disjointness that follows from membership being single-valued.
async fn assert_membership(
    mgn: &Mgn,
    case: &str,
    waves: &[String],
    expected: &BTreeMap<String, Option<String>>,
) {
    for (application_id, wave) in expected {
        let reported = wave_of(mgn, case, application_id).await;
        assert_eq!(
            reported.as_deref(),
            wave.as_deref(),
            "case {case:?}: expected application {application_id:?} to report wave \
             {wave:?}, got {reported:?}"
        );
    }

    let mut listed_memberships = 0usize;
    for wave_id in waves {
        let mut members: Vec<String> = expected
            .iter()
            .filter(|(_, wave)| wave.as_deref() == Some(wave_id.as_str()))
            .map(|(application_id, _)| application_id.clone())
            .collect();
        members.sort();

        let selected = applications_of_wave(mgn, case, wave_id).await;
        assert_eq!(
            selected, members,
            "case {case:?}: expected the waveIDs filter to select {members:?} for wave \
             {wave_id:?}, got {selected:?}"
        );
        let counted = total_applications(mgn, case, wave_id).await;
        assert_eq!(
            counted,
            members.len() as i64,
            "case {case:?}: expected wave {wave_id:?} to count {} applications, got {counted}",
            members.len()
        );
        listed_memberships += selected.len();
    }

    let placed = expected.values().filter(|wave| wave.is_some()).count();
    assert_eq!(
        listed_memberships, placed, // membership is single-valued, so the sets are disjoint
        "case {case:?}: an application belongs to at most one wave, so the waves must list \
         {placed} memberships in total, got {listed_memberships}"
    );
}

/// Whatever order and interleaving the membership calls arrive in, the state every reader
/// reports is the fold of them by the rule — and a repeated call changes neither the
/// membership nor the records' own timestamps.
#[tokio::test]
async fn a_drawn_sequence_of_membership_calls_folds_into_the_state_every_reader_reports() {
    for (case_index, steps) in drawn_sequences().into_iter().enumerate() {
        let setup = format!("seed {SEQUENCE_SEED:?} case {case_index}");
        let mgn = Mgn::new();
        mgn.initialize().await;

        let mut waves = Vec::with_capacity(WAVES);
        for index in 0..WAVES {
            waves.push(create_wave(&mgn, &setup, &format!("cutover-wave-{index}")).await);
        }
        let mut applications = Vec::with_capacity(APPLICATIONS);
        for index in 0..APPLICATIONS {
            applications.push(create_application(&mgn, &setup, &format!("payroll-{index}")).await);
        }
        // A created application is in no wave, which is where every drawn sequence starts.
        let mut expected: BTreeMap<String, Option<String>> = applications
            .iter()
            .map(|application_id| (application_id.clone(), None))
            .collect();
        assert_membership(&mgn, &setup, &waves, &expected).await;

        for (step_index, (operation, wave_index, named_indices)) in steps.iter().enumerate() {
            let wave_id = &waves[*wave_index];
            let named: Vec<String> = named_indices
                .iter()
                .map(|index| applications[*index].clone())
                .collect();
            let case = format!(
                "{setup} step {step_index}: {} on wave {wave_index} naming applications \
                 {named_indices:?}",
                operation.name()
            );
            let request = json!({"waveID": wave_id, "applicationIDs": named});

            // The rule, folded over the drawn step: associating puts every named
            // application in this wave whatever wave held it; disassociating clears only
            // those this wave holds.
            for application_id in &named {
                let membership = expected
                    .get_mut(application_id)
                    .unwrap_or_else(|| panic!("case {case:?}: {application_id:?} is in the pool"));
                match operation {
                    Operation::Associate => *membership = Some(wave_id.clone()),
                    Operation::Disassociate => {
                        if membership.as_deref() == Some(wave_id.as_str()) {
                            *membership = None;
                        }
                    }
                }
            }

            match operation {
                Operation::Associate => associate(&mgn, &case, &request).await,
                Operation::Disassociate => disassociate(&mgn, &case, &request).await,
            }
            assert_membership(&mgn, &case, &waves, &expected).await;

            // `@idempotent`: the identical call again answers the same success and changes
            // nothing — not the membership, and not the records' own timestamps.
            let mut stamps = Vec::with_capacity(applications.len());
            for application_id in &applications {
                stamps.push(last_modified(&mgn, &case, application_id).await);
            }
            match operation {
                Operation::Associate => associate(&mgn, &case, &request).await,
                Operation::Disassociate => disassociate(&mgn, &case, &request).await,
            }
            assert_membership(&mgn, &case, &waves, &expected).await;
            for (application_id, stamp) in applications.iter().zip(&stamps) {
                let reported = last_modified(&mgn, &case, application_id).await;
                assert_eq!(
                    &reported, stamp,
                    "case {case:?}: a repeat changed nothing about application \
                     {application_id:?}, so its lastModifiedDateTime must stand at \
                     {stamp:?}, got {reported:?}"
                );
            }
        }
    }
}
