// SPDX-License-Identifier: CC0-1.0

//! The STATE a delete leaves on both entity-set families, and the class
//! an id that resolves to no set is refused with, end to end over the wire:
//! `DeleteThreatEntitySet` / `DeleteTrustedEntitySet` read back through
//! `GetThreatEntitySet` / `GetTrustedEntitySet`.
//!
//! `entity_set_delete_confirmation.rs` owns that the confirm-delete poll ENDS and
//! `entity_set_delete_observability.rs` what the calls beside the read answer; this
//! suite owns that the removal is IMMEDIATE and the shape of the refusal that follows
//! it.
//!
//! Every request goes through [`smithy_server_runtime::MultiServiceRouter::dispatch`]
//! (the harness lives in the `detector_lifecycle` suite), so routing, restJson1
//! (de)serialization and the handlers are exercised together.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than over one
//! call:
//!
//! 1. A delete REMOVES the set: the read of the deleted id is refused from the very
//!    first call after the delete, whatever status the set was in when the delete
//!    arrived, and it stays refused — no read ever answers 200 again, and no later
//!    call walks the set back into the detector's holdings.
//! 2. The removal reaches the whole family at once: the listing stops naming the set
//!    and the update and a repeated delete answer that same refusal.
//! 3. An id the detector holds no set for is refused with the entity sets' one absence
//!    refusal, whatever put it out of reach — an id no create ever minted, an id
//!    another detector minted, and an id a delete has taken away — and on every
//!    operation that carries one: HTTP 404 under the modelled
//!    `ResourceNotFoundException`, carrying the family's one fixed
//!    sentence, which interpolates nothing from the request.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::detector_lifecycle::{call, call_in, enabled_detector, new_router, Router};
use crate::set_delete_terminality::assert_entity_set_absent;
use service_com_amazonaws_guardduty_guarddutyapiservice::state::{
    ENTITY_SET_ACTIVE, ENTITY_SET_INACTIVE,
};

/// How long a poll may run before the emulator is considered to have left the deletion
/// unfinished. Generous on purpose: every loop below ends on the CONDITION it polls
/// for, and this is only the deadline past which a never-ending wait is reported as the
/// defect it is rather than hanging the suite.
const DEADLINE: Duration = Duration::from_secs(60);

/// The gap between two reads of a poll. Only the pause between attempts; no loop below
/// ever ends on it.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One entity-set family: the collection segment under `/detector/{DetectorId}` and the
/// member its create reports the minted id in
/// (`smithy_query(operation="CreateThreatEntitySet,CreateTrustedEntitySet")`).
struct Family {
    case: &'static str,
    segment: &'static str,
    id_member: &'static str,
}

/// Both families: they share the deletion rule, so neither may drift from it.
const FAMILIES: [Family; 2] = [
    Family {
        case: "threat entity set",
        segment: "threatentityset",
        id_member: "threatEntitySetId",
    },
    Family {
        case: "trusted entity set",
        segment: "trustedentityset",
        id_member: "trustedEntitySetId",
    },
];

/// One case: the create body, and whether the create's own transition is waited out
/// before the delete arrives.
struct Row {
    case: &'static str,
    create: Value,
    settle_first: bool,
}

/// The rows differ along what the rule generalises over: the status the set held when
/// the delete arrived (a settled one and a transitional one), the `*EntitySetFormat`
/// the create stored (members of `ThreatEntitySetFormat`, which the trusted family
/// models identically — `smithy_query(shape="ThreatEntitySetFormat")`), the S3 URL form
/// of the `Location`, whether the caller activated the set, whether it carried an
/// `ExpectedBucketOwner`, the number of tags and the size of the `Name`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an ACTIVE set deleted once its create settled",
            create: json!({
                "name": "progression_probe-1",
                "format": "TXT",
                "location": "s3://guardduty-lists/progression/list.txt",
                "activate": true,
                "tags": {"team": "secops"},
            }),
            settle_first: true,
        },
        Row {
            case: "an ACTIVATING set deleted mid-transition",
            create: json!({
                "name": "p".repeat(300),
                "format": "OTX_CSV",
                "location": "https://guardduty-lists.s3.us-west-2.amazonaws.com/progression/o.csv",
                "activate": true,
                "expectedBucketOwner": "123456789012",
            }),
            settle_first: false,
        },
        Row {
            case: "an INACTIVE set the caller never activated",
            create: json!({
                "name": "a",
                "format": "STIX",
                "location": "https://s3.amazonaws.com/guardduty-lists/progression/deep/t.stix",
                "activate": false,
            }),
            settle_first: true,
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

    /// Create one set in `region`'s detector, answering the id the create minted.
    async fn create_in(
        &self,
        router: &Router,
        region: &str,
        detector_id: &str,
        body: Value,
        case: &str,
    ) -> String {
        let (status, got) = call_in(
            router,
            region,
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

    /// Read a set back, failing the test if the read did not answer 200.
    async fn read(&self, router: &Router, detector_id: &str, set_id: &str, case: &str) -> Value {
        let (status, body) = self.get(router, detector_id, set_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read to answer 200, got {status} {body:?}"
        );
        body
    }

    /// Read `set_id` until it reports `want`, or until [`DEADLINE`] has passed — the
    /// CONDITION ends the wait, never a fixed pause.
    async fn read_until_status(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        want: &str,
        case: &str,
    ) {
        let deadline = Instant::now() + DEADLINE;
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

    /// The ids this family's listing names. The collections here are bounded well under
    /// the modelled page size, so one page holds them all.
    async fn listed(&self, router: &Router, detector_id: &str, case: &str) -> Vec<String> {
        let (status, got) = call(router, "GET", &self.collection(detector_id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the listing to answer 200, got {status} {got:?}"
        );
        got[format!("{}s", self.id_member)]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Assert the read, the update and a repeated delete of `set_id` all answer the
    /// family's absence refusal, so the refusal is the whole family's and not one
    /// operation's.
    async fn assert_absent_everywhere(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        case: &str,
    ) {
        let (status, body) = self.get(router, detector_id, set_id).await;
        assert_entity_set_absent(&format!("{case}: read"), status, &body, set_id);
        assert!(
            body.get("status").is_none(),
            "case {case:?}: a refused read must report no entity set, got {body:?}"
        );
        let (status, body) = self.update_raw(router, detector_id, set_id).await;
        assert_entity_set_absent(&format!("{case}: update"), status, &body, set_id);
        let (status, body) = self.delete_raw(router, detector_id, set_id).await;
        assert_entity_set_absent(&format!("{case}: delete"), status, &body, set_id);
    }
}

/// How many times the read of a deleted id is repeated to show the refusal is the
/// state the store is in rather than a phase: every read after the first agrees.
const REPEATED_READS: usize = 3;

/// The Region every case below works against, and the one its harness signs for.
const REGION: &str = "us-east-1";

/// Another Region, whose detector is a store of its own.
const OTHER_REGION: &str = "eu-west-1";

// ---------------------------------------------------------------------------
// Rules 1 and 2: the delete takes the set out of reach at once.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_delete_takes_the_set_out_of_reach_at_once_and_keeps_it_there() {
    for family in &FAMILIES {
        for row in rows() {
            let case = format!("{}: {}", family.case, row.case);
            let case = case.as_str();
            // One store per row: the trusted family holds one set at a time, so a row
            // cannot share a detector with the next.
            let router = new_router();
            let detector_id = enabled_detector(&router).await;
            let set_id = family
                .create_in(&router, REGION, &detector_id, row.create.clone(), case)
                .await;
            if row.settle_first {
                let want = if row.create["activate"] == json!(true) {
                    ENTITY_SET_ACTIVE
                } else {
                    ENTITY_SET_INACTIVE
                };
                family
                    .read_until_status(&router, &detector_id, &set_id, want, case)
                    .await;
            }
            // What the create stored, as the read reports it before the delete: the
            // set really is there, so the refusals below are about the removal.
            let before = family.read(&router, &detector_id, &set_id, case).await;
            assert_eq!(
                before["name"], row.create["name"],
                "case {case:?}: expected the stored name before the delete, got {before:?}"
            );

            let (status, body) = family.delete_raw(&router, &detector_id, &set_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the delete to answer 200, got {status} {body:?}"
            );
            // Rule 2: the set stops being one the detector holds at once.
            let listing = family.listed(&router, &detector_id, case).await;
            assert!(
                !listing.contains(&set_id),
                "case {case:?}: the listing must stop naming the deleted set, got {listing:?}"
            );

            // Rule 1: the record is GONE, so the first read after the delete is already
            // the absence refusal — there is no window in which a deleted set reads
            // back — and a handful of further reads agree, so the refusal is the state
            // the store is in and not a phase.
            for attempt in 1..=REPEATED_READS {
                let (status, body) = family.get(&router, &detector_id, &set_id).await;
                assert_entity_set_absent(
                    &format!("{case}: read {attempt} after the delete"),
                    status,
                    &body,
                    &set_id,
                );
                for member in ["name", "format", "location", "createdAt", "status"] {
                    assert!(
                        body.get(member).is_none(),
                        "case {case:?}: a refused read must report no entity set, got {member} in \
                         {body:?}"
                    );
                }
            }

            // Rules 1 and 2: and the id stays refused on every operation that carries
            // it.
            family
                .assert_absent_everywhere(&router, &detector_id, &set_id, case)
                .await;
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 3: one absence refusal, whatever put the id out of reach.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_entity_set_id_that_resolves_to_nothing_earns_the_one_absence_refusal() {
    for family in &FAMILIES {
        let case = family.case;
        let router = new_router();
        let detector_id = enabled_detector(&router).await;
        // A live set of the same family, so every refusal below is about the id in the
        // request rather than about an empty collection.
        let live = family
            .create_in(&router, REGION, &detector_id, rows()[0].create.clone(), case)
            .await;

        // Well-formed ids (the 32-hex form this service mints) that no create here
        // minted, differing along the value so the rule is not about one of them.
        for unminted in [
            "00000000000000000000000000000000",
            "ffffffffffffffffffffffffffffffff",
            "0123456789abcdef0123456789abcdef",
        ] {
            family
                .assert_absent_everywhere(
                    &router,
                    &detector_id,
                    unminted,
                    &format!("{case}: an id no create minted"),
                )
                .await;
        }

        // An id another Region's detector really holds: a well-formed id this service
        // minted, naming no set in this store.
        let (status, body) = call_in(
            &router,
            OTHER_REGION,
            "POST",
            "/detector",
            Some(json!({"enable": true})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the other Region's detector to be created, got {status} \
             {body:?}"
        );
        let elsewhere = body["detectorId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a detectorId, got {body:?}"))
            .to_string();
        let theirs = family
            .create_in(
                &router,
                OTHER_REGION,
                &elsewhere,
                rows()[2].create.clone(),
                case,
            )
            .await;
        family
            .assert_absent_everywhere(
                &router,
                &detector_id,
                &theirs,
                &format!("{case}: an id another detector minted"),
            )
            .await;

        // None of those refusals touched the set this detector does hold.
        let still_there = family.read(&router, &detector_id, &live, case).await;
        assert_eq!(
            still_there["name"], rows()[0].create["name"],
            "case {case:?}: the live set must be untouched, got {still_there:?}"
        );
    }
}
