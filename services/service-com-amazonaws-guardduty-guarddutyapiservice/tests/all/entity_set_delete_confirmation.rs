// SPDX-License-Identifier: CC0-1.0

//! The CONFIRM-DELETE POLL a client runs on both entity-set families, end to end over
//! the wire: delete the set, then read its id until the read is refused — the loop an
//! SDK waiter and every teardown routine runs to establish that a deletion has
//! completed.
//!
//! `entity_set_delete_observability.rs` owns what the call right after a delete
//! answers and `entity_set_delete_retention.rs` what repeated churn leaves behind;
//! this suite owns the rule those two cannot state: that the loop ENDS, and what a
//! caller is allowed to see while it runs.
//!
//! Every request goes through [`smithy_server_runtime::MultiServiceRouter::dispatch`]
//! (the harness lives in the `detector_lifecycle` suite), so routing, restJson1
//! (de)serialization and the handlers are exercised together.
//!
//! The rules under test, asserted over a TABLE spanning both families and everything
//! the rule generalises over — the status the set held when the delete arrived
//! (settled and transitional, in both directions), the `*EntitySetFormat` the create
//! stored, the S3 URL form of the `Location`, whether the caller activated the set,
//! whether it carried an `ExpectedBucketOwner`, the number of tags and the size of the
//! `Name`:
//!
//! 1. An accepted delete reaches a terminal, observable outcome: a loop that reads the
//!    deleted id until the read is refused ENDS, and it ends on the entity-set
//!    families' absence refusal — HTTP 400 under the `InvalidInputException` class in
//!    the modelled `BadRequestException` envelope, carrying the family's one fixed
//!    sentence.
//! 2. Nothing the poll sees before that ending describes a live set: a 200 answered on
//!    a deleted id may only report a status the set's own enum carries for a deletion
//!    (`DELETE_PENDING` or `DELETED` — see [`DELETION_STATUSES`]), never one of the
//!    statuses a set that is still in service reports.
//! 3. The ending is terminal and shared by every operation that carries the id: the
//!    read, the update and a repeated delete all answer that same refusal afterwards,
//!    the listing names the id no more, and the delete-then-recreate orchestration the
//!    poll gates proceeds — a create reusing the deleted set's own request is served as
//!    a resource of its own.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::detector_lifecycle::{call, enabled_detector, new_router, Router};
use crate::set_delete_terminality::assert_entity_set_absent;
use service_com_amazonaws_guardduty_guarddutyapiservice::ops::types::{
    THREAT_ENTITY_SET_STATUS_VALUES, TRUSTED_ENTITY_SET_STATUS_VALUES,
};
use service_com_amazonaws_guardduty_guarddutyapiservice::state::{
    ENTITY_SET_ACTIVE, ENTITY_SET_INACTIVE,
};

/// How long the confirm-delete poll may run before the emulator is considered to have
/// left the deletion unfinished. Generous on purpose: the loop ends on the CONDITION
/// it polls for, and this is only the deadline past which a never-ending wait is
/// reported as the defect it is rather than hanging the suite.
const CONFIRMATION_DEADLINE: Duration = Duration::from_secs(60);

/// The gap between two reads of a poll. Only the pause between attempts; no loop below
/// ever ends on it.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The members of the entity-set status enums that report a DELETION rather than a set
/// in service: `ThreatEntitySetStatus` and `TrustedEntitySetStatus` are both
/// `INACTIVE | ACTIVATING | ACTIVE | DEACTIVATING | ERROR | DELETE_PENDING | DELETED`
/// (`smithy_query(shape="ThreatEntitySetStatus")`,
/// `smithy_query(shape="TrustedEntitySetStatus")`), and these two are the pair a
/// delete can put a set in. Both are checked against each family's own catalog below,
/// so this hand-written pair cannot drift from the model.
const DELETION_STATUSES: [&str; 2] = ["DELETE_PENDING", "DELETED"];

/// One entity-set family: the collection segment under `/detector/{DetectorId}`, the
/// member its create reports the minted id in, the member its listing names ids in and
/// the catalog of statuses its reads may report.
struct Family {
    case: &'static str,
    segment: &'static str,
    id_member: &'static str,
    ids_member: &'static str,
    status_values: &'static [&'static str],
}

/// Both families, so neither can drift from the shared deletion rule.
const FAMILIES: [Family; 2] = [
    Family {
        case: "threat entity set",
        segment: "threatentityset",
        id_member: "threatEntitySetId",
        ids_member: "threatEntitySetIds",
        status_values: THREAT_ENTITY_SET_STATUS_VALUES,
    },
    Family {
        case: "trusted entity set",
        segment: "trustedentityset",
        id_member: "trustedEntitySetId",
        ids_member: "trustedEntitySetIds",
        status_values: TRUSTED_ENTITY_SET_STATUS_VALUES,
    },
];

/// What happens to the set between its create and its delete, so the delete arrives at
/// a set in a different status in each row.
#[derive(Clone, Copy, PartialEq)]
enum BeforeDelete {
    /// The delete follows the create immediately, so it arrives while the create's own
    /// transition is still running (or at a set that was stored settled).
    AtOnce,
    /// The create's transition is waited out first, so the delete arrives at a settled
    /// set.
    Settled,
    /// An update asks GuardDuty to stop using the set first, so the delete arrives at
    /// a set transitioning the other way.
    Deactivating,
}

/// One case: the create body, and what happens before the delete.
struct Row {
    case: &'static str,
    create: Value,
    before_delete: BeforeDelete,
}

/// The rows differ along what the rule generalises over: the status the set held when
/// the delete arrived — transitional in both directions and settled in both — the
/// FORMAT (members of `ThreatEntitySetFormat`, which the trusted family models
/// identically: `smithy_query(shape="ThreatEntitySetFormat")` lists TXT, STIX,
/// OTX_CSV, ALIEN_VAULT, PROOF_POINT and FIRE_EYE), the S3 URL form of the location,
/// whether the set was activated, whether it recorded an expected bucket owner, the
/// number of tags and the size of the name (both ends of the modelled `len 1..300`).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an ACTIVATING set deleted while its create still transitions",
            create: json!({
                "name": "confirm_poll-activating",
                "format": "TXT",
                "location": "s3://guardduty-lists/confirm/activating.txt",
                "activate": true,
            }),
            before_delete: BeforeDelete::AtOnce,
        },
        Row {
            case: "an ACTIVE set deleted once its create settled",
            create: json!({
                "name": "P",
                "format": "PROOF_POINT",
                "location": "https://guardduty-lists.s3.us-east-2.amazonaws.com/confirm/proof.csv",
                "activate": true,
                "tags": {"team": "secops"},
            }),
            before_delete: BeforeDelete::Settled,
        },
        Row {
            case: "an INACTIVE set the caller never activated",
            create: json!({
                "name": "a".repeat(300),
                "format": "ALIEN_VAULT",
                "location": "https://s3.amazonaws.com/guardduty-lists/confirm/deep/alien.csv",
                "activate": false,
                "expectedBucketOwner": "000000000000",
                "tags": {"team": "secops", "env": "test", "owner": "fixer"},
            }),
            before_delete: BeforeDelete::Settled,
        },
        Row {
            case: "a DEACTIVATING set deleted while an update turns it off",
            create: json!({
                "name": "confirm_poll-deactivating",
                "format": "STIX",
                "location": "s3://guardduty-lists/confirm/threat.stix",
                "activate": true,
                "expectedBucketOwner": "123456789012",
            }),
            before_delete: BeforeDelete::Deactivating,
        },
    ]
}

impl Family {
    fn collection(&self, detector_id: &str) -> String {
        format!("/detector/{detector_id}/{}", self.segment)
    }

    fn resource(&self, detector_id: &str, set_id: &str) -> String {
        format!("{}/{set_id}", self.collection(detector_id))
    }

    async fn create(&self, router: &Router, detector_id: &str, body: Value, case: &str) -> String {
        let (status, got) = call(
            router,
            "POST",
            &self.collection(detector_id),
            Some(body),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to answer 200, got {status} {got:?}"
        );
        got[self.id_member]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a {} from the create, got {got:?}",
                    self.id_member
                )
            })
            .to_string()
    }

    async fn get(&self, router: &Router, detector_id: &str, set_id: &str) -> (u16, Value) {
        call(router, "GET", &self.resource(detector_id, set_id), None).await
    }

    /// Read a set back, failing the test if the read did not answer 200.
    async fn read(&self, router: &Router, detector_id: &str, set_id: &str, case: &str) -> Value {
        let (status, body) = self.get(router, detector_id, set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read to answer 200, got {status} {body:?}"
        );
        body
    }

    async fn delete_raw(&self, router: &Router, detector_id: &str, set_id: &str) -> (u16, Value) {
        call(router, "DELETE", &self.resource(detector_id, set_id), None).await
    }

    async fn delete(&self, router: &Router, detector_id: &str, set_id: &str, case: &str) {
        let (status, got) = self.delete_raw(router, detector_id, set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the delete to answer 200, got {status} {got:?}"
        );
    }

    /// An update carrying only `activate`, used both to turn a set off before its
    /// delete and to show a later update of a deleted id is refused.
    async fn update_raw(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        body: Value,
    ) -> (u16, Value) {
        call(
            router,
            "POST",
            &self.resource(detector_id, set_id),
            Some(body),
        )
        .await
    }

    /// The ids this family's listing names. The collections here hold at most a couple
    /// of sets, well under the modelled page size, so one page holds them all.
    async fn listed(&self, router: &Router, detector_id: &str, case: &str) -> Vec<String> {
        let (status, got) = call(router, "GET", &self.collection(detector_id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the listing to answer 200, got {status} {got:?}"
        );
        got[self.ids_member]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Read `set_id` until it reports `want`, or until [`CONFIRMATION_DEADLINE`] has
    /// passed — the CONDITION ends the wait, never a fixed pause. The record waited on
    /// here is one the service still holds, so a read that does not answer 200 fails
    /// the wait.
    async fn read_until_status(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        want: &str,
        case: &str,
    ) {
        let deadline = Instant::now() + CONFIRMATION_DEADLINE;
        loop {
            let body = self.read(router, detector_id, set_id, case).await;
            if body["status"].as_str() == Some(want) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {set_id} never reached {want}, last read {body:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The confirm-delete poll itself: read `set_id` until the read is REFUSED, the way
    /// a client establishes that a deletion has completed.
    ///
    /// Rule 1 is that this loop ends, and ends on the entity sets' absence refusal;
    /// rule 2 is asserted on every 200 it sees on the way there.
    async fn read_until_refused(&self, router: &Router, detector_id: &str, set_id: &str, case: &str) {
        let deadline = Instant::now() + CONFIRMATION_DEADLINE;
        loop {
            let (status, body) = self.get(router, detector_id, set_id).await;
            if status != 200 {
                assert_entity_set_absent(
                    &format!("{case}: the read the confirm-delete poll ended on"),
                    status,
                    &body,
                    set_id,
                );
                return;
            }
            // Rule 2: a 200 on an id whose delete was accepted may only report the
            // deletion in progress or finished — never a set still in service.
            let reported = body["status"].as_str().unwrap_or_default();
            assert!(
                DELETION_STATUSES.contains(&reported),
                "case {case:?}: a read of a deleted set may only report one of \
                 {DELETION_STATUSES:?}, got {reported:?} {body:?}"
            );
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the delete of {set_id} never completed — the read is still \
                 answering {status} {body:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// Both deletion statuses are members of each family's modelled status enum, so the
/// pair rule 2 tolerates is the model's and not this suite's invention.
#[test]
fn the_deletion_statuses_are_members_of_both_entity_set_status_enums() {
    for family in &FAMILIES {
        for status in DELETION_STATUSES {
            assert!(
                family.status_values.contains(&status),
                "case {:?}: expected {status} among the modelled statuses, got {:?}",
                family.case,
                family.status_values
            );
        }
    }
}

#[tokio::test]
async fn a_confirm_delete_poll_ends_on_the_entity_set_absence_refusal() {
    for family in &FAMILIES {
        for row in rows() {
            let case = format!("{}: {}", family.case, row.case);
            let case = case.as_str();
            // One store per row: the trusted family holds one set at a time, so a row
            // cannot share a detector with the next.
            let router = new_router();
            let detector_id = enabled_detector(&router).await;
            let set_id = family
                .create(&router, &detector_id, row.create.clone(), case)
                .await;

            match row.before_delete {
                BeforeDelete::AtOnce => {}
                BeforeDelete::Settled => {
                    // The status the create's own transition settles on: a set the
                    // caller asked GuardDuty to use ends ACTIVE, one it did not is
                    // stored INACTIVE, which is settled already.
                    let want = if row.create["activate"] == json!(true) {
                        ENTITY_SET_ACTIVE
                    } else {
                        ENTITY_SET_INACTIVE
                    };
                    family
                        .read_until_status(&router, &detector_id, &set_id, want, case)
                        .await;
                }
                BeforeDelete::Deactivating => {
                    family
                        .read_until_status(&router, &detector_id, &set_id, ENTITY_SET_ACTIVE, case)
                        .await;
                    let (status, body) = family
                        .update_raw(&router, &detector_id, &set_id, json!({"activate": false}))
                        .await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: expected the update that turns the set off to answer \
                         200, got {status} {body:?}"
                    );
                }
            }

            // The set is really in service before the delete, so the poll below ends
            // because the removal completed and not because the create never landed.
            let before = family.read(&router, &detector_id, &set_id, case).await;
            let live = before["status"].as_str().unwrap_or_default().to_string();
            assert!(
                family.status_values.contains(&live.as_str())
                    && !DELETION_STATUSES.contains(&live.as_str()),
                "case {case:?}: expected a set in service before the delete, got {before:?}"
            );

            family.delete(&router, &detector_id, &set_id, case).await;

            // Rule 1: the poll a client confirms a deletion with ends, on the absence
            // refusal both families answer an id that resolves to nothing with.
            family
                .read_until_refused(&router, &detector_id, &set_id, case)
                .await;

            // Rule 3: that ending is shared by every operation carrying the id, and it
            // does not move once reached.
            for attempt in 1..=2 {
                let (status, body) = family.get(&router, &detector_id, &set_id).await;
                assert_entity_set_absent(&format!("{case}: read {attempt}"), status, &body, &set_id);
                let (status, body) = family
                    .update_raw(&router, &detector_id, &set_id, json!({"name": "must-not-land"}))
                    .await;
                assert_entity_set_absent(
                    &format!("{case}: update {attempt}"),
                    status,
                    &body,
                    &set_id,
                );
                let (status, body) = family.delete_raw(&router, &detector_id, &set_id).await;
                assert_entity_set_absent(
                    &format!("{case}: delete {attempt}"),
                    status,
                    &body,
                    &set_id,
                );
            }
            let listing = family.listed(&router, &detector_id, case).await;
            assert!(
                !listing.contains(&set_id),
                "case {case:?}: the listing must not name the deleted {set_id}, got {listing:?}"
            );

            // Rule 3: the orchestration the poll gates proceeds — the same create is
            // served again and mints a resource of its own, while the confirmed id
            // stays refused.
            let replacement = family
                .create(&router, &detector_id, row.create.clone(), case)
                .await;
            assert_ne!(
                replacement, set_id,
                "case {case:?}: the recreate must mint a resource of its own, got {set_id} again"
            );
            let read_back = family
                .read(&router, &detector_id, &replacement, case)
                .await;
            assert_eq!(
                read_back["name"], row.create["name"],
                "case {case:?}: the recreated set must report the name it was created with, got \
                 {read_back:?}"
            );
            let (status, body) = family.get(&router, &detector_id, &set_id).await;
            assert_entity_set_absent(
                &format!("{case}: the confirmed id after the recreate"),
                status,
                &body,
                &set_id,
            );
        }
    }
}
