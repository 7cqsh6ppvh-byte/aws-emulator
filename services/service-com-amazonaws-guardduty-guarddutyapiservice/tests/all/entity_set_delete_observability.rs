// SPDX-License-Identifier: CC0-1.0

//! What a client that DELETES an entity set and then calls again observes, on both
//! entity-set families, end to end over the wire.
//!
//! `threat_entity_set_delete.rs` and `trusted_entity_set_delete.rs` own one family's
//! delete each; this suite owns the one rule every later call on the deleted id
//! follows.
//!
//! Every request goes through [`smithy_server_runtime::MultiServiceRouter::dispatch`]
//! (the harness lives in the `detector_lifecycle` suite), so routing, restJson1
//! (de)serialization, modelled-constraint validation and the handlers are exercised
//! together.
//!
//! The rules under test, asserted over a TABLE spanning both families and everything
//! the rule generalises over — the status the set was in when the delete arrived
//! (including the transitional one), the `*EntitySetFormat` the create stored, the S3
//! URL form of the location, whether the caller activated the set, whether it carried
//! an `ExpectedBucketOwner`, the number of tags, the size of the name and the number of
//! sets deleted under one detector:
//!
//! 1. A served delete is OBSERVABLE through the read: the set reports the delete
//!    members of its status enum — `DELETE_PENDING` while the removal is in flight,
//!    then the terminal `DELETED` — and once the record is finally gone every call on
//!    that id is refused with the entity sets' absence refusal, the 400 the only
//!    client error these operations model carries. Which is what lets a client
//!    confirm a deletion either by polling for the terminal status or by reading
//!    until the read is refused.
//! 2. The set stops being one the detector HOLDS the instant the delete is served,
//!    though: the listing stops naming it, an update and a second delete are refused
//!    with that same absence while a live sibling of the same family still reads back
//!    with the status its own create left it on, and a refused call writes nothing.
//! 3. The refusal is a LOOKUP and not a constant: an id of the same form no create ever
//!    minted earns the same refusal under the very detector whose live set still reads
//!    back.
//!
//! `entity_set_delete_retention.rs` owns what repeated create-and-delete CHURN leaves
//! behind, and `entity_set_delete_absence.rs` the other ways an entity-set id fails to
//! resolve.

use serde_json::{json, Value};

use crate::detector_lifecycle::{call, enabled_detector, new_router, Router};
use crate::set_delete_terminality::{
    assert_entity_set_absent, read_entity_set_until_absent, ABSENT_SET_ID,
};
use service_com_amazonaws_guardduty_guarddutyapiservice::state::{
    ENTITY_SET_ACTIVE, ENTITY_SET_DELETED, ENTITY_SET_DELETE_PENDING, ENTITY_SET_INACTIVE,
};

/// How long a poll may wait for a status the clock owes before the test gives up.
/// Generous on purpose: the wait ends on the CONDITION, and this is only the deadline
/// past which the emulator is considered broken.
const SETTLE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// The gap between two reads of a poll. Only the pause between attempts; no loop
/// below ever ends on it.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

/// How many times a call on a deleted id is repeated to show the refusal is not a
/// phase: every call after the first agrees.
const REPEATED_CALLS: usize = 3;

/// One entity-set family: the collection segment under `/detector/{DetectorId}`, the
/// member its create reports the minted id in and the member its listing names ids
/// in.
struct Family {
    case: &'static str,
    segment: &'static str,
    id_member: &'static str,
    ids_member: &'static str,
}

/// Both families, so neither can drift from the shared rule.
const FAMILIES: [Family; 2] = [
    Family {
        case: "threat entity set",
        segment: "threatentityset",
        id_member: "threatEntitySetId",
        ids_member: "threatEntitySetIds",
    },
    Family {
        case: "trusted entity set",
        segment: "trustedentityset",
        id_member: "trustedEntitySetId",
        ids_member: "trustedEntitySetIds",
    },
];

/// One case: the create body, and whether the set's own transition is waited out
/// before the delete arrives.
struct Row {
    case: &'static str,
    create: Value,
    /// Whether to wait for the create's transition to settle before deleting, so the
    /// delete arrives at a settled set in one row and mid-transition in another.
    settle_first: bool,
}

/// The rows differ along what the rule generalises over: the status the set held when
/// the delete arrived, the FORMAT (members of `ThreatEntitySetFormat`, which the
/// trusted family models identically — `smithy_query(shape="ThreatEntitySetFormat")`
/// lists TXT, STIX, OTX_CSV, ALIEN_VAULT, PROOF_POINT and FIRE_EYE), the S3 URL form
/// of the location, whether the set was activated, whether it recorded an expected
/// bucket owner, the number of tags and the size of the name (both ends of the
/// modelled `len 1..300`).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an ACTIVE set, settled before the delete",
            create: json!({
                "name": "deletion_probe-1",
                "format": "TXT",
                "location": "s3://guardduty-lists/probe.txt",
                "activate": true,
                "tags": {"team": "secops"},
            }),
            settle_first: true,
        },
        Row {
            case: "an ACTIVATING set, deleted mid-transition",
            create: json!({
                "name": "a",
                "format": "OTX_CSV",
                "location": "https://guardduty-lists.s3.us-west-2.amazonaws.com/otx.csv",
                "activate": true,
            }),
            settle_first: false,
        },
        Row {
            case: "an INACTIVE set the caller never activated",
            create: json!({
                "name": "f".repeat(300),
                "format": "FIRE_EYE",
                "location": "https://s3.amazonaws.com/guardduty-lists/deep/nested/fire-eye.txt",
                "activate": false,
                "expectedBucketOwner": "000000000000",
                "tags": {"team": "secops", "env": "test"},
            }),
            settle_first: true,
        },
        Row {
            case: "a STIX set with an expected bucket owner",
            create: json!({
                "name": "STIX_set-2",
                "format": "STIX",
                "location": "s3://guardduty-lists/threat.stix",
                "activate": false,
                "expectedBucketOwner": "123456789012",
            }),
            settle_first: false,
        },
    ]
}

impl Family {
    async fn create(&self, router: &Router, detector_id: &str, body: Value, case: &str) -> String {
        let (status, got) = call(
            router,
            "POST",
            &format!("/detector/{detector_id}/{}", self.segment),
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

    fn resource(&self, detector_id: &str, set_id: &str) -> String {
        format!("/detector/{detector_id}/{}/{set_id}", self.segment)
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

    async fn delete(&self, router: &Router, detector_id: &str, set_id: &str, case: &str) {
        let (status, got) = self.delete_raw(router, detector_id, set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the delete to answer 200, got {status} {got:?}"
        );
    }

    async fn delete_raw(&self, router: &Router, detector_id: &str, set_id: &str) -> (u16, Value) {
        call(router, "DELETE", &self.resource(detector_id, set_id), None).await
    }

    /// An update naming only the set's `Name`, so a refusal cannot be mistaken for a
    /// rejection of what it would have written.
    async fn update_raw(&self, router: &Router, detector_id: &str, set_id: &str) -> (u16, Value) {
        call(
            router,
            "POST",
            &self.resource(detector_id, set_id),
            Some(json!({"name": "must-not-land"})),
        )
        .await
    }

    /// The ids this family's listing names. The collections here are bounded well
    /// under the modelled page size, so one page holds them all.
    async fn listed(&self, router: &Router, detector_id: &str, case: &str) -> Vec<String> {
        let (status, got) = call(
            router,
            "GET",
            &format!("/detector/{detector_id}/{}", self.segment),
            None,
        )
        .await;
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

    /// Read `set_id` until it reports `want`, or until [`SETTLE_DEADLINE`] has passed
    /// — the CONDITION ends the wait, never a fixed pause. The record being waited on
    /// here is one the service still holds, so a read that does not answer 200 is a
    /// failure of the wait.
    async fn read_until_status(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        want: &str,
        case: &str,
    ) -> Value {
        let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, body) = self.get(router, detector_id, set_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a record the service still holds must stay readable while it \
                 settles, got {status} {body:?}"
            );
            if body["status"].as_str() == Some(want) {
                return body;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: {set_id} never reached {want}, last read {body:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Assert the delete of `set_id` is OBSERVABLE on its own id and refused for
    /// every call that would act on the set: the read reports a delete member of the
    /// status enum and settles on the terminal one, while the update and a second
    /// delete — however often they are repeated — are refused with the family's
    /// absence, because the set is no longer one the detector holds.
    async fn assert_delete_is_observable_and_writes_refused(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        case: &str,
    ) {
        let (status, body) = self.get(router, detector_id, set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a set whose delete was accepted stays readable while its record is \
             retained, got {status} {body:?}"
        );
        let reported = body["status"].as_str().unwrap_or_default().to_string();
        assert!(
            reported == ENTITY_SET_DELETE_PENDING || reported == ENTITY_SET_DELETED,
            "case {case:?}: expected {ENTITY_SET_DELETE_PENDING} or {ENTITY_SET_DELETED} after \
             the delete, got {body:?}"
        );
        let settled = self
            .read_until_status(router, detector_id, set_id, ENTITY_SET_DELETED, case)
            .await;
        assert_eq!(
            settled["name"].as_str(),
            body["name"].as_str(),
            "case {case:?}: a deleted record still reports what the create stored, got {settled:?}"
        );

        for attempt in 1..=REPEATED_CALLS {
            let (status, body) = self.update_raw(router, detector_id, set_id).await;
            assert_entity_set_absent(&format!("{case}: update {attempt}"), status, &body, set_id);

            let (status, body) = self.delete_raw(router, detector_id, set_id).await;
            assert_entity_set_absent(&format!("{case}: delete {attempt}"), status, &body, set_id);
        }
    }

    /// Assert every one of a handful of consecutive calls on `set_id` — the read, the
    /// update and the delete — is refused as absent, once the record is gone, so the
    /// removal is settled rather than a phase a caller can read its way out of.
    async fn assert_every_call_refused(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        case: &str,
    ) {
        // The record of a set whose delete has just been accepted is RETAINED to be
        // reported, so the read is refused once the clock has taken it away: the wait
        // ends on that refusal, and an id the detector holds no record for at all is
        // refused by the first read.
        read_entity_set_until_absent(router, detector_id, self.segment, set_id, case).await;
        for attempt in 1..=REPEATED_CALLS {
            let (status, body) = self.get(router, detector_id, set_id).await;
            assert_entity_set_absent(&format!("{case}: read {attempt}"), status, &body, set_id);
            assert!(
                body.get("status").is_none(),
                "case {case:?}: a refused read must report no entity set, got {body:?}"
            );

            let (status, body) = self.update_raw(router, detector_id, set_id).await;
            assert_entity_set_absent(&format!("{case}: update {attempt}"), status, &body, set_id);

            let (status, body) = self.delete_raw(router, detector_id, set_id).await;
            assert_entity_set_absent(&format!("{case}: delete {attempt}"), status, &body, set_id);
        }
    }
}

// ---------------------------------------------------------------------------
// Rules 1 and 3: the delete completes, so the id stops resolving at once.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_deleted_entity_set_stops_resolving_for_every_operation() {
    for family in &FAMILIES {
        // Every row's store and deleted id, kept so the wait for the record to go is
        // taken ONCE for the whole family: the deletes all happened before the first
        // wait ends, so every later row's record is already due.
        let mut awaiting_removal: Vec<(Router, String, String, String)> = Vec::new();
        for row in rows() {
            let case = format!("{}: {}", family.case, row.case);
            let case = case.as_str();
            // One store per row: the trusted family keeps one set at a time, so a row
            // cannot share a detector with the next.
            let router = new_router();
            let detector_id = enabled_detector(&router).await;
            let set_id = family
                .create(&router, &detector_id, row.create.clone(), case)
                .await;
            if row.settle_first {
                // The status the create's own transition settles on: a set the caller
                // asked GuardDuty to use ends ACTIVE, one it did not is stored
                // INACTIVE, which is settled already.
                let want = if row.create["activate"] == json!(true) {
                    ENTITY_SET_ACTIVE
                } else {
                    ENTITY_SET_INACTIVE
                };
                family
                    .read_until_status(&router, &detector_id, &set_id, want, case)
                    .await;
            }
            // The set is really there before the delete, so the refusals below are
            // about the removal and not about a create that never landed.
            let created = family.read(&router, &detector_id, &set_id, case).await;
            assert_eq!(
                created["name"], row.create["name"],
                "case {case:?}: expected the stored name before the delete, got {created:?}"
            );

            family.delete(&router, &detector_id, &set_id, case).await;

            // Rule 1: the removal is observable on the id — DELETE_PENDING, then the
            // terminal DELETED — while rule 2 holds for every call that would act on
            // the set: the update and a second delete are refused at once, however
            // often they are repeated.
            family
                .assert_delete_is_observable_and_writes_refused(
                    &router,
                    &detector_id,
                    &set_id,
                    case,
                )
                .await;

            // Rule 3: the refusal is a lookup over the store, so an id of the same
            // form no create ever minted earns it too.
            let (status, body) = family.get(&router, &detector_id, ABSENT_SET_ID).await;
            assert_entity_set_absent(case, status, &body, ABSENT_SET_ID);

            // Rule 2: the detector's collection names nothing of this family now,
            // and the name the deleted set held is free for a replacement that is a
            // resource of its own.
            let listing = family.listed(&router, &detector_id, case).await;
            assert!(
                listing.is_empty(),
                "case {case:?}: the listing must name nothing after the only set was deleted, \
                 got {listing:?}"
            );
            let replacement = family
                .create(&router, &detector_id, row.create.clone(), case)
                .await;
            assert_ne!(
                replacement, set_id,
                "case {case:?}: a replacement must be a resource of its own, got {set_id} again"
            );
            let read_back = family
                .read(&router, &detector_id, &replacement, case)
                .await;
            assert_eq!(
                read_back["location"], created["location"],
                "case {case:?}: the replacement must report the location it was created with, \
                 got {read_back:?}"
            );
            awaiting_removal.push((router, detector_id, set_id, case.to_string()));
        }

        // Rule 1, the end of it: once the record the delete retained is gone, every
        // call on that id — the read included — is the family's absence refusal, and
        // the replacement created above did not revive it.
        for (router, detector_id, set_id, case) in &awaiting_removal {
            family
                .assert_every_call_refused(router, detector_id, set_id, case)
                .await;
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 2: the removal reaches the id named and leaves a live sibling alone.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn deleting_an_entity_set_leaves_its_live_siblings_alone() {
    // The rows differ along HOW MANY of a detector's sets are deleted: the trusted
    // family holds one at a time, so it is driven one set per cycle, while the threat
    // family holds several and has two deleted out from under a live sibling.
    for family in &FAMILIES {
        let case = format!("{}: deleted beside a live sibling", family.case);
        let case = case.as_str();
        let router = new_router();
        let detector_id = enabled_detector(&router).await;

        let mut deleted: Vec<String> = Vec::new();
        for index in 0..2 {
            let id = family
                .create(
                    &router,
                    &detector_id,
                    json!({
                        "name": format!("collection_probe-{index}"),
                        "format": "TXT",
                        "location": format!("s3://guardduty-lists/probe-{index}.txt"),
                        "activate": index % 2 == 0,
                    }),
                    case,
                )
                .await;
            family.delete(&router, &detector_id, &id, case).await;
            let listing = family.listed(&router, &detector_id, case).await;
            assert!(
                !listing.contains(&id),
                "case {case:?}: the listing must stop naming the deleted {id}, got {listing:?}"
            );
            deleted.push(id);
        }

        // A live sibling, to show the listing names what the detector really holds
        // rather than nothing at all.
        let live = family
            .create(
                &router,
                &detector_id,
                json!({
                    "name": "collection_probe-live",
                    "format": "STIX",
                    "location": "s3://guardduty-lists/live.txt",
                    "activate": false,
                }),
                case,
            )
            .await;
        let listing = family.listed(&router, &detector_id, case).await;
        assert_eq!(
            listing,
            vec![live.clone()],
            "case {case:?}: the listing must name exactly the live set, got {listing:?}"
        );

        // Every deleted id is refused by every operation that carries one, while the
        // live sibling is untouched by those refusals.
        for id in &deleted {
            family
                .assert_every_call_refused(&router, &detector_id, id, case)
                .await;
        }
        let body = family.read(&router, &detector_id, &live, case).await;
        assert_eq!(
            body["status"].as_str().unwrap_or_default(),
            ENTITY_SET_INACTIVE,
            "case {case:?}: the live sibling must still read back unused, got {body:?}"
        );
        assert_eq!(
            body["name"].as_str().unwrap_or_default(),
            "collection_probe-live",
            "case {case:?}: the live sibling must still report its stored name, got {body:?}"
        );
    }
}
