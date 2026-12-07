// SPDX-License-Identifier: CC0-1.0

//! That a DELETED entity set is gone the moment its delete answers, end to end over
//! the wire, on both entity-set families: `DeleteThreatEntitySet` /
//! `DeleteTrustedEntitySet` followed straight away by `GetThreatEntitySet` /
//! `GetTrustedEntitySet`.
//!
//! Every request goes through [`smithy_server_runtime::MultiServiceRouter::dispatch`]
//! (the harness lives in the `detector_lifecycle` suite), so routing, restJson1
//! (de)serialization and the handlers are exercised together.
//!
//! The rule under test, asserted over a TABLE rather than over one call: a delete of
//! a detector's entity set takes the set off the detector when the call is served, so
//! the very NEXT read of that id — not a later one — is the missing-resource refusal
//! both families word an absence with (HTTP 404 under the modelled
//! `ResourceNotFoundException`, carrying the one fixed sentence
//! [`crate::set_delete_terminality::assert_entity_set_absent`] pins), and no read ever
//! answers 200 for it again. There is no window in which a deleted set reads back:
//! that is what lets a client confirm a removal with a single read, and what makes a
//! read of a live sibling mean the set really is there.
//!
//! The rows differ along everything the rule generalises over: the family, the status
//! the set held when the delete arrived (settled in use, settled unused, and both
//! transitional statuses — mid-activation and mid-deactivation), the `*EntitySetFormat`
//! the create stored, the S3 URL form of the `Location`, whether the set carried an
//! `ExpectedBucketOwner`, the number of tags, the size of the `Name` (both ends of the
//! modelled `len 1..300`), and whether the detector still holds a live sibling of the
//! same family.
//!
//! `entity_set_delete_progression.rs` owns what a sequence of calls on the deleted id
//! answers, `entity_set_absence_is_a_missing_resource.rs` which refusal an id that
//! resolves to nothing earns, and `set_delete_terminality.rs` how the four
//! detector-scoped set families differ in what a delete leaves behind.

use serde_json::{json, Value};

use crate::detector_lifecycle::{call, enabled_detector, new_router, Router};
use crate::set_delete_terminality::assert_entity_set_absent;
use service_com_amazonaws_guardduty_guarddutyapiservice::state::{
    ENTITY_SET_ACTIVATING, ENTITY_SET_ACTIVE, ENTITY_SET_DEACTIVATING, ENTITY_SET_INACTIVE,
};

/// How long a poll may wait for a status the clock owes before the test gives up.
/// Generous on purpose: every wait below ends on the CONDITION it is waiting for, and
/// this is only the deadline past which the emulator is considered broken.
const SETTLE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// The gap between two reads of a poll. Only the pause between attempts; no loop below
/// ever ends on it.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

/// How many reads of the deleted id are taken, so the refusal is shown to be the state
/// the store is in and not one answer.
const REPEATED_READS: usize = 3;

/// One entity-set family: the collection segment under `/detector/{DetectorId}` and the
/// member its create reports the minted id in
/// (`smithy_query(operation="CreateThreatEntitySet,CreateTrustedEntitySet")`).
struct Family {
    case: &'static str,
    segment: &'static str,
    id_member: &'static str,
}

/// Both families, so neither can drift from the shared removal rule.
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

/// What the set is driven to before the delete arrives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BeforeDelete {
    /// Nothing: the delete arrives while the create's own transition is still
    /// running, so the set is in the transitional status its create opened.
    CreateTransition,
    /// The status the create settles on is waited out first.
    Settled,
    /// An update reverses the activation and the delete arrives while THAT transition
    /// is still running, so the set is in the other transitional status.
    UpdateTransition,
}

/// One case: the create body, what the set is driven to before the delete, and whether
/// the detector keeps a live sibling of the same family.
struct Row {
    case: &'static str,
    create: Value,
    before_delete: BeforeDelete,
    /// Only the threat family may hold a sibling: "at any given time, you can have
    /// only one trusted entity set"
    /// (`smithy_query(query="doc",shape="CreateTrustedEntitySet")`).
    with_live_sibling: bool,
}

/// The rows: each one differs from the others in the status the delete arrives at, the
/// format, the location form, the tag count, the name length and whether a live sibling
/// shares the detector. The formats are members of `ThreatEntitySetFormat`, which the
/// trusted family models identically (`smithy_query(shape="ThreatEntitySetFormat")`
/// lists TXT, STIX, OTX_CSV, ALIEN_VAULT, PROOF_POINT and FIRE_EYE).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a set in use, deleted once its create settled",
            create: json!({
                "name": "immediate_removal-1",
                "format": "TXT",
                "location": "s3://guardduty-lists/immediate/list.txt",
                "activate": true,
                "tags": {"team": "secops"},
            }),
            before_delete: BeforeDelete::Settled,
            with_live_sibling: false,
        },
        Row {
            case: "a set stored unused, with a bucket owner and two tags",
            create: json!({
                "name": "i".repeat(300),
                "format": "ALIEN_VAULT",
                "location": "https://guardduty-lists.s3.us-west-2.amazonaws.com/immediate/a.csv",
                "activate": false,
                "expectedBucketOwner": "123456789012",
                "tags": {"team": "secops", "env": "test"},
            }),
            before_delete: BeforeDelete::Settled,
            with_live_sibling: false,
        },
        Row {
            case: "a set deleted mid-activation",
            create: json!({
                "name": "i",
                "format": "PROOF_POINT",
                "location": "https://s3.amazonaws.com/guardduty-lists/immediate/deep/p.txt",
                "activate": true,
            }),
            before_delete: BeforeDelete::CreateTransition,
            with_live_sibling: false,
        },
        Row {
            case: "a set deleted mid-deactivation",
            create: json!({
                "name": "immediate_removal-4",
                "format": "STIX",
                "location": "s3://guardduty-lists/immediate/t.stix",
                "activate": true,
            }),
            before_delete: BeforeDelete::UpdateTransition,
            with_live_sibling: false,
        },
        Row {
            case: "a set deleted out from under a live sibling",
            create: json!({
                "name": "immediate_removal-5",
                "format": "FIRE_EYE",
                "location": "s3://guardduty-lists/immediate/f.txt",
                "activate": false,
            }),
            before_delete: BeforeDelete::Settled,
            with_live_sibling: true,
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

    /// Create one set of this family, answering the id the create minted.
    async fn create(&self, router: &Router, detector_id: &str, body: Value, case: &str) -> String {
        let (status, got) = call(router, "POST", &self.collection(detector_id), Some(body)).await;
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

    /// Read `set_id` until it reports `want`, or until [`SETTLE_DEADLINE`] has passed —
    /// the CONDITION ends the wait, never a fixed pause. The record waited on here is
    /// one nothing has deleted, so a read that does not answer 200 fails the wait.
    async fn read_until_status(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        want: &str,
        case: &str,
    ) {
        let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
        loop {
            let body = self.read(router, detector_id, set_id, case).await;
            if body["status"].as_str() == Some(want) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: {set_id} never reached {want}, last read {body:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The ids this family's listing names. The collections here hold at most two sets,
    /// well under the modelled page size, so one page holds them all.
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
}

/// The status a create's own transition settles on: a set the caller asked GuardDuty to
/// use ends in use, one it did not is stored unused.
fn settled_status(create: &Value) -> &'static str {
    if create["activate"] == json!(true) {
        ENTITY_SET_ACTIVE
    } else {
        ENTITY_SET_INACTIVE
    }
}

/// The transitional status the set is in when the delete arrives, for a row that does
/// not wait for a settled one: the one its create opened, or the one an update's
/// reversed activation opened.
fn transitional_status(row: &Row) -> &'static str {
    match row.before_delete {
        BeforeDelete::CreateTransition => ENTITY_SET_ACTIVATING,
        BeforeDelete::UpdateTransition => ENTITY_SET_DEACTIVATING,
        BeforeDelete::Settled => settled_status(&row.create),
    }
}

// ---------------------------------------------------------------------------
// The rule: the read of a deleted entity set is refused by the very next call.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_read_after_an_entity_set_delete_is_refused_at_once() {
    for family in &FAMILIES {
        for row in rows() {
            if row.with_live_sibling && family.segment == "trustedentityset" {
                // The trusted family holds one set at a time, so it has no sibling row.
                continue;
            }
            let case = format!("{}: {}", family.case, row.case);
            let case = case.as_str();
            // One store per row, so what a read reports is this row's work.
            let router = new_router();
            let detector_id = enabled_detector(&router).await;

            let sibling = if row.with_live_sibling {
                Some(
                    family
                        .create(
                            &router,
                            &detector_id,
                            json!({
                                "name": "immediate_removal-sibling",
                                "format": "TXT",
                                "location": "s3://guardduty-lists/immediate/sibling.txt",
                                "activate": false,
                            }),
                            case,
                        )
                        .await,
                )
            } else {
                None
            };

            let set_id = family
                .create(&router, &detector_id, row.create.clone(), case)
                .await;
            if row.before_delete == BeforeDelete::Settled {
                family
                    .read_until_status(
                        &router,
                        &detector_id,
                        &set_id,
                        settled_status(&row.create),
                        case,
                    )
                    .await;
            }
            if row.before_delete == BeforeDelete::UpdateTransition {
                // Reverse the activation the create asked for, so the delete arrives
                // while the set is on its way out of use.
                let (status, body) = call(
                    &router,
                    "POST",
                    &family.resource(&detector_id, &set_id),
                    Some(json!({"activate": false})),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the update to answer 200, got {status} {body:?}"
                );
            }

            // The set is really there, in the status this row drives it to, so the
            // refusals below are about the removal and not about a create that never
            // landed.
            let before = family.read(&router, &detector_id, &set_id, case).await;
            let want = transitional_status(&row);
            assert_eq!(
                before["status"].as_str().unwrap_or_default(),
                want,
                "case {case:?}: expected the delete to arrive at {want}, got {before:?}"
            );

            let (status, body) = call(
                &router,
                "DELETE",
                &family.resource(&detector_id, &set_id),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the delete to answer 200, got {status} {body:?}"
            );

            // The rule: the FIRST read after the delete is already the refusal, and so
            // is every read after it — there is no window in which the deleted set
            // reads back, whatever status it was in.
            for attempt in 1..=REPEATED_READS {
                let (status, body) = family.get(&router, &detector_id, &set_id).await;
                assert_entity_set_absent(
                    &format!("{case}: read {attempt} after the delete"),
                    status,
                    &body,
                    &set_id,
                );
                for member in ["name", "format", "location", "status", "createdAt"] {
                    assert!(
                        body.get(member).is_none(),
                        "case {case:?}: read {attempt} must report no entity set, got {member} \
                         in {body:?}"
                    );
                }
            }

            // The listing agrees with the read: the deleted id is named no more.
            let listing = family.listed(&router, &detector_id, case).await;
            assert!(
                !listing.contains(&set_id),
                "case {case:?}: the listing must stop naming the deleted set, got {listing:?}"
            );

            // And the refusal is this id's, not every id's: a live sibling of the same
            // family still reads back with what its own create stored.
            if let Some(sibling) = &sibling {
                let body = family.read(&router, &detector_id, sibling, case).await;
                assert_eq!(
                    body["name"].as_str().unwrap_or_default(),
                    "immediate_removal-sibling",
                    "case {case:?}: the live sibling must still report its stored name, got \
                     {body:?}"
                );
                assert!(
                    listing.contains(sibling),
                    "case {case:?}: the listing must still name the live sibling, got {listing:?}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The same rule from the client's side: one read confirms a removal.
// ---------------------------------------------------------------------------

/// A create-delete-read cycle repeated on one detector: every cycle's single read is
/// the refusal, so a client's confirmation never needs a second call, and nothing of an
/// earlier cycle is readable once a later one has run.
#[tokio::test]
async fn one_read_confirms_an_entity_set_removal_on_every_cycle() {
    for family in &FAMILIES {
        let case = format!("{}: repeated create-delete-read", family.case);
        let case = case.as_str();
        let router = new_router();
        let detector_id = enabled_detector(&router).await;

        let mut deleted: Vec<String> = Vec::new();
        for cycle in 0..3 {
            let set_id = family
                .create(
                    &router,
                    &detector_id,
                    json!({
                        "name": format!("confirmation_probe-{cycle}"),
                        "format": "TXT",
                        "location": format!("s3://guardduty-lists/confirm-{cycle}.txt"),
                        // Alternating, so a cycle's delete arrives at a set in use and
                        // the next one's at a set stored unused.
                        "activate": cycle % 2 == 0,
                    }),
                    case,
                )
                .await;
            let (status, body) = call(
                &router,
                "DELETE",
                &family.resource(&detector_id, &set_id),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: cycle {cycle}: expected the delete to answer 200, got {status} \
                 {body:?}"
            );
            let (status, body) = family.get(&router, &detector_id, &set_id).await;
            assert_entity_set_absent(
                &format!("{case}: cycle {cycle}'s confirming read"),
                status,
                &body,
                &set_id,
            );
            deleted.push(set_id);
        }

        // Every cycle's id is still refused once the later cycles have run, and the
        // collection is empty: the churn left nothing readable behind.
        for (cycle, set_id) in deleted.iter().enumerate() {
            let (status, body) = family.get(&router, &detector_id, set_id).await;
            assert_entity_set_absent(
                &format!("{case}: cycle {cycle} re-read after the churn"),
                status,
                &body,
                set_id,
            );
        }
        let listing = family.listed(&router, &detector_id, case).await;
        assert!(
            listing.is_empty(),
            "case {case:?}: every set was deleted, so the listing must name none, got {listing:?}"
        );
    }
}
