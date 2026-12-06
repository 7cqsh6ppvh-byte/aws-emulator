// SPDX-License-Identifier: CC0-1.0

//! WHICH REFUSAL an entity-set id that resolves to no record earns, end to end over
//! the wire, across both families (threat and trusted) and all three operations that
//! carry such an id (the read, the update and the delete).
//!
//! Every request goes through [`smithy_server_runtime::MultiServiceRouter::dispatch`]
//! (the harness lives in the `detector_lifecycle` suite), so routing, restJson1
//! (de)serialization and the handlers are exercised together.
//!
//! The rules under test, each asserted over a TABLE rather than over one call:
//!
//! 1. An identifier that resolves to NO RESOURCE is refused as a missing resource:
//!    HTTP 404 under the `ResourceNotFoundException` class — the shape this SERVICE
//!    models for a resource it does not hold (`httpError` 404, members `message` and
//!    `type`: `smithy_query(shape="ResourceNotFoundException")`) — in the body's
//!    `__type` and its `type` member and in the `x-amzn-errortype` header an SDK
//!    resolves the error shape from, carrying the family's one fixed sentence
//!    ([`crate::set_delete_terminality::assert_entity_set_absent`]).
//! 2. That answer does not depend on HOW the id came to name no record: a
//!    well-formed value no create minted, a stored id in another spelling, the
//!    sibling family's stored id, an id another endpoint's detector minted, and one
//!    whose own delete has run its course are all the same absence — and the same one
//!    on the read, the update and the delete.
//! 3. It is a DIFFERENT claim from a request the service cannot accept, which keeps
//!    its 400: an id outside the alphabet the member is constrained to is a
//!    constraint violation, and an unresolvable `DetectorId` is the detector family's
//!    own rejection. A client can therefore tell "the resource is gone" (retry the
//!    waiter, swallow it in teardown) from "your request was wrong" (surface it).
//! 4. Each refusal is a LOOKUP over the store rather than a constant: the id the
//!    create minted still reads back 200 with what the create stored, and reports no
//!    entity set in any of the refusals above.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::detector_lifecycle::{
    call, enabled_detector, error_code, new_router, Router, ABSENT_DETECTOR_ID,
};
use crate::entity_set_id_refusal_classes::assert_entity_set_id_constraint_violation;
use crate::set_delete_terminality::assert_entity_set_absent;
use service_com_amazonaws_guardduty_guarddutyapiservice::scaffolded::INVALID_INPUT_EXCEPTION;

/// How long the delete-until-gone poll of rule 2's last row may run before the
/// emulator is considered to have left the removal unfinished. Generous on purpose:
/// the loop ends on the CONDITION it polls for, and this is only the deadline past
/// which a never-ending wait is reported rather than hanging the suite.
const REMOVAL_DEADLINE: Duration = Duration::from_secs(60);

/// The gap between two reads of that poll. Only the pause between attempts; no loop
/// below ever ends on it.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A well-formed identifier (32 lowercase hex characters, the form every id this
/// service mints takes) that no create here ever minted.
const UNMINTED_ID: &str = "0f1e2d3c4b5a69780f1e2d3c4b5a6978";

/// An identifier outside the alphabet an entity-set id is constrained to
/// (`[A-Za-z0-9]+`), used only to show rule 3's other side.
const MALFORMED_ID: &str = "gone-for-good";

/// The name every create below stores, so a read that succeeds can be told from one
/// that answered a fabricated set.
const STORED_NAME: &str = "absence-probe";

/// One entity-set family: the collection segment under `/detector/{DetectorId}`, the
/// wire name of the id member its requests carry, the member its create reports the
/// minted id in and a member of its own `*Format` enum
/// (`smithy_query(operation="GetThreatEntitySet,GetTrustedEntitySet")`,
/// `smithy_query(shape="ThreatEntitySetFormat,TrustedEntitySetFormat")`).
struct Family {
    case: &'static str,
    segment: &'static str,
    id_member: &'static str,
    format: &'static str,
    location: &'static str,
}

const FAMILIES: [Family; 2] = [
    Family {
        case: "threat entity set",
        segment: "threatentityset",
        id_member: "threatEntitySetId",
        format: "OTX_CSV",
        location: "s3://guardduty-lists/absence/threat.csv",
    },
    Family {
        case: "trusted entity set",
        segment: "trustedentityset",
        id_member: "trustedEntitySetId",
        format: "FIRE_EYE",
        location: "s3://guardduty-lists/absence/trusted.csv",
    },
];

impl Family {
    fn collection(&self, detector_id: &str) -> String {
        format!("/detector/{detector_id}/{}", self.segment)
    }

    fn resource(&self, detector_id: &str, set_id: &str) -> String {
        format!("{}/{set_id}", self.collection(detector_id))
    }

    /// Create one set of this family and return the id it minted.
    async fn create(&self, router: &Router, detector_id: &str, case: &str) -> String {
        let (status, body) = call(
            router,
            "POST",
            &self.collection(detector_id),
            Some(json!({
                "name": STORED_NAME,
                "format": self.format,
                "location": self.location,
                "activate": false,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to answer 200, got {status} {body:?}"
        );
        body[self.id_member]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a {} from the create, got {body:?}",
                    self.id_member
                )
            })
            .to_string()
    }

    /// The three operations that carry an entity-set id. The update's body names only
    /// the set's `Name`, so a refusal cannot be mistaken for a rejection of what it
    /// would have written.
    fn requests(
        &self,
        detector_id: &str,
        set_id: &str,
    ) -> [(&'static str, &'static str, String, Option<Value>); 3] {
        let path = self.resource(detector_id, set_id);
        [
            ("read", "GET", path.clone(), None),
            (
                "update",
                "POST",
                path.clone(),
                Some(json!({"name": "must-not-land"})),
            ),
            ("delete", "DELETE", path, None),
        ]
    }

    /// Delete `set_id` and read it until the read is REFUSED, so the id named by rule
    /// 2's last row is one whose removal has run its course. The wait ends on the
    /// CONDITION — the first read that is not a 200 — never on a fixed pause.
    async fn delete_until_gone(&self, router: &Router, detector_id: &str, set_id: &str, case: &str) {
        let (status, body) = call(router, "DELETE", &self.resource(detector_id, set_id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the delete to answer 200, got {status} {body:?}"
        );
        let deadline = Instant::now() + REMOVAL_DEADLINE;
        loop {
            let (status, body) = call(router, "GET", &self.resource(detector_id, set_id), None).await;
            if status != 200 {
                assert_entity_set_absent(
                    &format!("{case}: the read the removal poll ended on"),
                    status,
                    &body,
                    set_id,
                );
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the removal of {set_id} never completed — the read still answers \
                 {status} {body:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Read `set_id` back and assert it is the set the create stored (rule 4).
    async fn assert_still_stored(&self, router: &Router, detector_id: &str, set_id: &str, case: &str) {
        let (status, body) = call(router, "GET", &self.resource(detector_id, set_id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the stored id to still resolve, got {status} {body:?}"
        );
        assert_eq!(
            body["name"].as_str(),
            Some(STORED_NAME),
            "case {case:?}: expected the stored name {STORED_NAME:?}, got {body:?}"
        );
    }
}

/// Assert a refusal reported no entity set at all: a body carrying the set's required
/// output members would be a 404 that still described a resource.
fn assert_reports_no_set(case: &str, body: &Value) {
    for member in ["name", "format", "location", "status"] {
        assert!(
            body.get(member).is_none(),
            "case {case:?}: a refusal must report no entity set, got {member} in {body:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rules 1, 2 and 4: every way an id can resolve to no record earns the one
// missing-resource refusal, on every operation that carries the id.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_entity_set_id_that_resolves_to_no_record_is_refused_as_a_missing_resource() {
    for (index, family) in FAMILIES.iter().enumerate() {
        let sibling = &FAMILIES[1 - index];

        // One endpoint holding a set of each family, and a second one of its own: the
        // id the second minted is well formed and real, and simply not one the first
        // endpoint's detector holds. A detector is the account's single resource in a
        // Region, so "another detector" is another endpoint.
        let router = new_router();
        let detector_id = enabled_detector(&router).await;

        // A set of this family whose own delete has run its course: its id was minted
        // by a create that was served, and the record is gone for good. It is created
        // and removed FIRST, because a delete frees the slot the set held at once —
        // the trusted family holds one set per detector at a time — so the set rule 4
        // reads back below is created afterwards.
        let condemned = family.create(&router, &detector_id, family.case).await;
        family
            .delete_until_gone(&router, &detector_id, &condemned, family.case)
            .await;

        let mine = family.create(&router, &detector_id, family.case).await;
        let theirs = sibling.create(&router, &detector_id, sibling.case).await;

        let elsewhere = new_router();
        let other_detector = enabled_detector(&elsewhere).await;
        let other_endpoint = family.create(&elsewhere, &other_detector, family.case).await;

        // Rule 2: each row is a well-formed id this detector holds no record for, and
        // why it holds none.
        let rows: [(String, &str); 5] = [
            (UNMINTED_ID.to_string(), "an id no create minted"),
            (mine.to_uppercase(), "the stored id in another spelling"),
            (theirs.clone(), "the sibling family's stored id"),
            (
                other_endpoint.clone(),
                "an id another endpoint's detector minted",
            ),
            (condemned.clone(), "an id whose delete has run its course"),
        ];

        for (id, why) in &rows {
            for (op, method, path, body) in family.requests(&detector_id, id) {
                let case = format!("{} {op}: {why}", family.case);
                let (status, got) = call(&router, method, &path, body).await;
                // Rule 1: the missing-resource refusal — status, class, envelope shape
                // and the family's one fixed sentence, naming neither the member nor
                // the value.
                assert_entity_set_absent(&case, status, &got, id);
                assert!(
                    !got["message"]
                        .as_str()
                        .unwrap_or_default()
                        .contains(family.id_member),
                    "case {case:?}: the absence names no member, got {got:?}"
                );
                assert_reports_no_set(&case, &got);
            }
        }

        // Rule 4: the ids the creates minted still resolve, so every refusal above was
        // a lookup over the store rather than a constant.
        family
            .assert_still_stored(&router, &detector_id, &mine, family.case)
            .await;
        sibling
            .assert_still_stored(&router, &detector_id, &theirs, sibling.case)
            .await;
        family
            .assert_still_stored(&elsewhere, &other_detector, &other_endpoint, family.case)
            .await;
    }
}

// ---------------------------------------------------------------------------
// Rule 3: a request the service cannot accept keeps its own 400, so the two
// claims stay distinguishable.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_request_the_service_cannot_accept_is_not_reported_as_a_missing_resource() {
    let router = new_router();
    let detector_id = enabled_detector(&router).await;

    for family in &FAMILIES {
        let stored = family.create(&router, &detector_id, family.case).await;

        // An id outside the alphabet the member is constrained to: a claim about the
        // REQUEST, decided before anything is resolved, so it keeps the 400 and the
        // validation template.
        for (op, method, path, body) in family.requests(&detector_id, MALFORMED_ID) {
            let case = format!("{} {op}: an id outside the alphabet", family.case);
            let (status, got) = call(&router, method, &path, body).await;
            assert_entity_set_id_constraint_violation(
                &case,
                status,
                &got,
                family.id_member,
                MALFORMED_ID,
            );
            assert_reports_no_set(&case, &got);
        }

        // A `DetectorId` that resolves to nothing is the DETECTOR family's own
        // rejection, which this family's absence must not borrow — and the id carried
        // under it is never reported as the missing resource.
        for (op, method, path, body) in family.requests(ABSENT_DETECTOR_ID, UNMINTED_ID) {
            let case = format!("{} {op}: an unresolvable detector", family.case);
            let (status, got) = call(&router, method, &path, body).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the detector rejection's 400, got {status} {got:?}"
            );
            let class = error_code(&got);
            assert_eq!(
                class, INVALID_INPUT_EXCEPTION,
                "case {case:?}: expected the {INVALID_INPUT_EXCEPTION} class, got {class:?} {got:?}"
            );
            assert_reports_no_set(&case, &got);
        }

        // Rule 4 again: neither refusal touched the stored set.
        family
            .assert_still_stored(&router, &detector_id, &stored, family.case)
            .await;
    }
}
