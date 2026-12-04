// SPDX-License-Identifier: CC0-1.0

//! What `StartSchemaMerge` treats as a modification already in progress, end to end over
//! HTTP.
//!
//! One rule is asserted here, over a TABLE spanning the states an association can be in
//! when a merge is initiated on it rather than the single request that exposed the defect:
//! initiating a merge is ACCEPTED (200, `MERGE_SCHEDULED`) whenever the association the
//! pair names still exists and is not being destroyed — including while the service
//! already owes it a merge, which the initiation is folded into — and refused 409
//! `ConcurrentModificationException`, with the service's fixed text, only while the
//! association's own DELETION is in flight, since a deletion leaves nothing to merge into
//! the Merged API.
//!
//! The rows differ along what the rule generalises over:
//!
//! * what the association owes when the initiation arrives — nothing (it has settled), the
//!   merge the create scheduled, the merge an accepted initiation scheduled, a merge still
//!   waiting for the source API's own schema creation, and the deletion a disassociate
//!   scheduled;
//! * the `MergeType` the association merges under, including the modelled default an
//!   association created with no `sourceApiAssociationConfig` carries.
//!
//! Each row also asserts the answer is not a bare status: the work the association owes
//! afterwards is still carried out by the clock with no further call, so an accepted
//! initiation ends in a merge that was PERFORMED and a refused one leaves the deletion to
//! come due.
//!
//! Nothing here waits for a fixed time: every wait is a poll on the CONDITION the
//! association reports, bounded by the suite's generous deadline, so a loaded machine and
//! a fast one reach the same assertions. The harness (`router`, `call`, `create_pair`,
//! `await_terminal_merge`) is the one the association suites already carry, so every
//! assertion goes through the router the production emulator mounts.

use serde_json::{json, Value};
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::source_api_association::{
    associate_path, await_terminal_merge, call, create_pair, get_path, install_source_schema,
    read_association, router, Answer, MERGE_DEADLINE, POLL_SPACING, SOURCE_SCHEMA,
    TERMINAL_MERGE_STATUSES,
};

/// The TEXT the refusal carries, written out here rather than read off the service's own
/// constant, so a change of wording is caught rather than followed.
const IN_PROGRESS_MESSAGE: &str =
    "This association currently has an operation in progress, please wait until that is complete";

/// `StartSchemaMerge`'s path.
///
/// The Merged API label takes the API-id form: an ARN carries `/`, which a non-greedy
/// path label does not match.
fn merge_path(merged_api_identifier: &str, association_id: &str) -> String {
    format!("/v1/mergedApis/{merged_api_identifier}/sourceApiAssociations/{association_id}/merge")
}

/// What the association owes when this row initiates its merge.
#[derive(Debug, Clone, Copy)]
enum Owed {
    /// Nothing: the merge the create scheduled has already been performed.
    Nothing,
    /// The merge creating the association scheduled.
    MergeFromTheCreate,
    /// The merge an accepted `StartSchemaMerge` scheduled, on an association that had
    /// already settled.
    MergeFromAnInitiation,
    /// The merge the create scheduled on a source API whose OWN schema creation the clock
    /// still owes — the merge that waits for what it carries.
    MergeWaitingForTheSourceSchema,
    /// The deletion a `DisassociateSourceGraphqlApi` scheduled.
    Deletion,
}

impl Owed {
    /// Whether an initiation made while this is owed must be refused.
    fn refuses(self) -> bool {
        matches!(self, Self::Deletion)
    }
}

/// One row: what the association owes, and the `MergeType` it merges under.
#[derive(Debug)]
struct Case {
    /// The row's label, used both in the API names and in every assertion message.
    label: &'static str,
    owed: Owed,
    /// The `mergeType` the create's `sourceApiAssociationConfig` asked for, or `None`
    /// when it asked for no config at all (the modelled default then applies).
    merge_type: Option<&'static str>,
}

/// The table: everything an association can owe when a merge is initiated on it, across
/// the whole `MergeType` value set and the association created with no config at all.
///
/// Source for the `MergeType` value set: `smithy_query(query="shape",
/// shape="SourceApiAssociationConfig")` — "Valid merge types are `MANUAL_MERGE`
/// (default) and `AUTO_MERGE`".
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "nothing owed, no config",
            owed: Owed::Nothing,
            merge_type: None,
        },
        Case {
            label: "the create's merge, no config",
            owed: Owed::MergeFromTheCreate,
            merge_type: None,
        },
        Case {
            label: "the create's merge, auto",
            owed: Owed::MergeFromTheCreate,
            merge_type: Some("AUTO_MERGE"),
        },
        Case {
            label: "an initiated merge, manual",
            owed: Owed::MergeFromAnInitiation,
            merge_type: Some("MANUAL_MERGE"),
        },
        Case {
            label: "a merge waiting for the source schema, no config",
            owed: Owed::MergeWaitingForTheSourceSchema,
            merge_type: None,
        },
        Case {
            label: "a scheduled deletion, manual",
            owed: Owed::Deletion,
            merge_type: Some("MANUAL_MERGE"),
        },
        Case {
            label: "a scheduled deletion, auto",
            owed: Owed::Deletion,
            merge_type: Some("AUTO_MERGE"),
        },
    ]
}

/// Associate the pair this row needs and return the Merged API id and the association id.
///
/// Every row but the one whose merge WAITS for it gives its source API a settled type
/// system first, so the merges of the association have a schema to carry and settle on
/// `MERGE_SUCCESS`: a merge that finds no type in its source API is not performed at all
/// (`source_api_merge_without_types`). The waiting row starts the same creation and does
/// not wait for it, so the merge the create schedules is one the service cannot perform
/// yet — the state the explicit merge trigger meets right after an association is made.
async fn associate(router: &MultiServiceRouter, case: &Case) -> (String, String) {
    let (source, merged) = create_pair(router, case.label).await;
    match case.owed {
        Owed::MergeWaitingForTheSourceSchema => {
            let started =
                crate::schema_creation::start_creation(router, &source.id, SOURCE_SCHEMA.as_bytes())
                    .await;
            assert_eq!(
                started.status, 200,
                "case {:?}: expected StartSchemaCreation 200 on the source API, got {started:?}",
                case.label
            );
        }
        _ => install_source_schema(router, case.label, &source.id).await,
    }
    let mut body = json!({"mergedApiIdentifier": merged.id});
    if let Some(merge_type) = case.merge_type {
        body["sourceApiAssociationConfig"] = json!({"mergeType": merge_type});
    }
    let created = call(router, "POST", &associate_path(&source.id), Some(body)).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: expected the association fixture to be created, got {} {:?}",
        case.label, created.status, created.body
    );
    let association_id = created.body["sourceApiAssociation"]["associationId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (merged.id, association_id)
}

/// Initiate the merge of `association_id` under `merged_api_id`.
async fn start_merge(
    router: &MultiServiceRouter,
    merged_api_id: &str,
    association_id: &str,
) -> Answer {
    call(
        router,
        "POST",
        &merge_path(merged_api_id, association_id),
        None,
    )
    .await
}

/// Assert one refused initiation: the status, the error shape and the fixed text the
/// model and the service give a modification already in progress.
fn assert_refused(answer: &Answer, case: &str, when: &str) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (409, "ConcurrentModificationException"),
        "case {case:?} ({when}): expected a 409 ConcurrentModificationException, got {} {} {:?}",
        answer.status,
        answer.error_type,
        answer.body
    );
    assert_eq!(
        answer.body["message"].as_str(),
        Some(IN_PROGRESS_MESSAGE),
        "case {case:?} ({when}): expected the message {IN_PROGRESS_MESSAGE:?}, got {:?}",
        answer.body["message"]
    );
    assert!(
        answer.body["sourceApiAssociationStatus"].is_null(),
        "case {case:?} ({when}): expected a refusal to report no status, got {:?}",
        answer.body
    );
}

/// Assert one accepted initiation: 200 and the non-terminal status an initiated merge
/// leaves the association in.
fn assert_accepted(answer: &Answer, case: &str, when: &str) {
    assert_eq!(
        answer.status, 200,
        "case {case:?} ({when}): expected StartSchemaMerge 200, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.body["sourceApiAssociationStatus"].as_str(),
        Some(state::MERGE_SCHEDULED),
        "case {case:?} ({when}): expected the initiated merge to be scheduled ({:?}), got {:?}",
        state::MERGE_SCHEDULED,
        answer.body["sourceApiAssociationStatus"]
    );
}

/// Bring the association to the state this row initiates its merge in.
async fn owe_what_the_row_owes(
    router: &MultiServiceRouter,
    case: &Case,
    merged_api_id: &str,
    association_id: &str,
) {
    match case.owed {
        // Creating the association already scheduled a merge, and the source API's schema
        // creation is settled, so this is the window the clock is about to close.
        Owed::MergeFromTheCreate | Owed::MergeWaitingForTheSourceSchema => {}
        Owed::Nothing => {
            await_terminal_merge(router, case.label, merged_api_id, association_id).await;
        }
        Owed::MergeFromAnInitiation => {
            await_terminal_merge(router, case.label, merged_api_id, association_id).await;
            let accepted = start_merge(router, merged_api_id, association_id).await;
            assert_accepted(&accepted, case.label, "on the association that had settled");
        }
        Owed::Deletion => {
            await_terminal_merge(router, case.label, merged_api_id, association_id).await;
            let deleted = call(
                router,
                "DELETE",
                &get_path(merged_api_id, association_id),
                None,
            )
            .await;
            assert_eq!(
                deleted.status, 200,
                "case {:?}: expected DisassociateSourceGraphqlApi 200, got {} {:?}",
                case.label, deleted.status, deleted.body
            );
        }
    }
}

#[tokio::test]
async fn a_merge_is_initiated_unless_the_association_is_being_destroyed() {
    let router = router();

    for case in cases() {
        let (merged_api_id, association_id) = associate(&router, &case).await;
        owe_what_the_row_owes(&router, &case, &merged_api_id, &association_id).await;

        // The initiation is made straight after the call that left the association owing
        // what this row owes, so the service still owes it.
        let answer = start_merge(&router, &merged_api_id, &association_id).await;

        if case.owed.refuses() {
            assert_refused(&answer, case.label, "while the deletion is in flight");
            // The refusal left the deletion where it was, so the clock still carries it
            // out and the association stops existing — reported as the absent association
            // it then is. A wait on the CONDITION: look again until the merge path answers
            // something other than the conflict.
            let deadline = tokio::time::Instant::now() + MERGE_DEADLINE;
            let gone = loop {
                let again = start_merge(&router, &merged_api_id, &association_id).await;
                if again.status != 409 {
                    break again;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "case {:?}: expected the deletion the clock owes to have been carried out, \
                     got {} {} {:?}",
                    case.label,
                    again.status,
                    again.error_type,
                    again.body
                );
                tokio::time::sleep(POLL_SPACING).await;
            };
            assert_eq!(
                (gone.status, gone.error_type.as_str()),
                (404, "NotFoundException"),
                "case {:?}: expected a 404 NotFoundException once the deletion came due, got {} \
                 {} {:?}",
                case.label,
                gone.status,
                gone.error_type,
                gone.body
            );
            continue;
        }

        assert_accepted(&answer, case.label, "while the association owes what it owes");

        // The accepted initiation left a REAL merge owed: the clock performs it with no
        // further call, and the association reports the merge it performed.
        let settled =
            await_terminal_merge(&router, case.label, &merged_api_id, &association_id).await;
        assert_eq!(
            settled["sourceApiAssociationStatus"].as_str(),
            Some(state::MERGE_SUCCESS),
            "case {:?}: expected the initiated merge to have been performed, got {settled:?}",
            case.label
        );
        let date: Value = settled["lastSuccessfulMergeDate"].clone();
        assert!(
            date.as_f64().is_some_and(|epoch| epoch > 0.0),
            "case {:?}: expected a merge date once the initiated merge ran, got {date:?}",
            case.label
        );
    }
}

/// The acceptance is keyed on the association STILL BEING THERE, not on which call asked
/// or how recently: every initiation made while the create's merge is still owed is
/// accepted and reports the scheduled status, and the merge the association ends up owing
/// is still performed afterwards.
///
/// A poll on the CONDITION, bounded by the suite's deadline: the loop reads the
/// association and initiates a merge until the read reports a terminal status. The window
/// it walks is the one a merge waiting for the source API's own schema creation opens, so
/// the loop has a window to walk however fast the host runs.
#[tokio::test]
async fn every_initiation_inside_the_non_terminal_window_is_accepted() {
    let router = router();
    let case = Case {
        label: "the whole window",
        owed: Owed::MergeWaitingForTheSourceSchema,
        merge_type: None,
    };
    let (merged_api_id, association_id) = associate(&router, &case).await;

    let deadline = tokio::time::Instant::now() + MERGE_DEADLINE;
    let mut inside = 0_usize;
    loop {
        let association =
            read_association(&router, case.label, &merged_api_id, &association_id).await;
        let status = association["sourceApiAssociationStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if TERMINAL_MERGE_STATUSES.contains(&status.as_str()) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {:?}: expected the merge the clock owes to have been performed, got \
             {association:?}",
            case.label
        );
        let answer = start_merge(&router, &merged_api_id, &association_id).await;
        assert_accepted(&answer, case.label, "inside the non-terminal window");
        inside += 1;
        tokio::time::sleep(POLL_SPACING).await;
    }
    assert!(
        inside > 0,
        "case {:?}: expected at least one initiation to be made inside the window the create \
         opened, got {inside}",
        case.label
    );

    // Past the window the call is accepted just the same, and the merge that admits is a
    // REAL one: the clock performs it and the association reports a merge date for it.
    let accepted = start_merge(&router, &merged_api_id, &association_id).await;
    assert_accepted(&accepted, case.label, "past the window");
    let settled = await_terminal_merge(&router, case.label, &merged_api_id, &association_id).await;
    assert_eq!(
        settled["sourceApiAssociationStatus"].as_str(),
        Some(state::MERGE_SUCCESS),
        "case {:?}: expected the accepted merge to have been performed, got {settled:?}",
        case.label
    );
    let date: Value = settled["lastSuccessfulMergeDate"].clone();
    assert!(
        date.as_f64().is_some_and(|epoch| epoch > 0.0),
        "case {:?}: expected a merge date once the accepted merge ran, got {date:?}",
        case.label
    );
}
