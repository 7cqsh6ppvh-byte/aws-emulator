// SPDX-License-Identifier: CC0-1.0

//! What a delete LEAVES BEHIND on the four detector-scoped set families — an
//! `IPSet`, a `ThreatIntelSet`, a `ThreatEntitySet` and a `TrustedEntitySet` — end to
//! end over the wire.
//!
//! Every request goes through [`smithy_server_runtime::MultiServiceRouter::dispatch`]
//! (the harness lives in the `detector_lifecycle` suite), so routing, restJson1
//! (de)serialization, modelled-constraint validation and the handlers are exercised
//! together.
//!
//! The rules under test, each asserted over a TABLE spanning the four families and
//! the status the set was in when the delete arrived, rather than over one call:
//!
//! 1. A delete takes the set off the detector the instant the call is served. What it
//!    LEAVES on the id is the family's own: an uploaded list keeps a READABLE record
//!    that reports the delete member of its own status enum
//!    (`smithy_query(shape="IpSetStatus")` carries `DELETE_PENDING` and `DELETED`)
//!    and still reports what the create stored, while an ENTITY SET keeps nothing —
//!    its record is gone, so the read is refused from the first call after the
//!    delete.
//! 2. An id the detector holds no record for is refused with its family's own
//!    absence refusal, and the SAME one whatever put the id out of reach — a value
//!    no create ever minted, or one whose delete has been accepted. The uploaded
//!    lists word it as the client rejection this service answers under HTTP 400 in
//!    the modelled `BadRequestException` envelope ([`assert_absence_refusal`]); the
//!    entity sets word it as the MISSING RESOURCE it is, HTTP 404 under the modelled
//!    `ResourceNotFoundException` ([`assert_entity_set_absent`]) — except that
//!    an id outside the alphabet an
//!    entity-set id is constrained to is refused as a CONSTRAINT violation there,
//!    before anything is resolved.
//! 3. A SECOND delete is that same refusal, and writes nothing: the detector's own
//!    `UpdatedAt` moved on the first delete and does not move again.
//! 4. The collection stops naming a deleted set, and the name it held is free: a
//!    create that reuses it is served and mints a different id, so a client that
//!    deletes and re-creates never collides with a ghost.

use serde_json::{json, Value};

use crate::detector_lifecycle::{call, enabled_detector, error_code, error_shape, new_router, Router};
use crate::entity_set_id_refusal_classes::assert_entity_set_id_constraint_violation;
use service_com_amazonaws_guardduty_guarddutyapiservice::scaffolded::{
    BAD_REQUEST_EXCEPTION, ENTITY_SET_NOT_FOUND_MESSAGE, INVALID_INPUT_EXCEPTION,
    RESOURCE_NOT_FOUND_EXCEPTION,
};
use service_com_amazonaws_guardduty_guarddutyapiservice::state::{
    ENTITY_SET_ACTIVE, ENTITY_SET_INACTIVE,
    IP_SET_ACTIVE, IP_SET_DELETED, IP_SET_INACTIVE, NO_SUCH_RESOURCE_MESSAGE,
    THREAT_INTEL_SET_ACTIVE, THREAT_INTEL_SET_DELETED, THREAT_INTEL_SET_INACTIVE,
};

/// A well-formed set id (32 lowercase hex characters, the form this service mints)
/// that no create ever minted.
pub(crate) const ABSENT_SET_ID: &str = "0123456789abcdef0123456789abcdef";

/// How long a poll may wait for a status the clock owes before the test gives up.
/// Generous on purpose: every wait below ends on the CONDITION it is waiting for, and
/// this is only the deadline past which the emulator is considered broken.
const SETTLE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// The gap between two reads of a poll. Only the pause between attempts; no loop
/// below ever ends on it.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

/// Assert `status`/`body` is the absence refusal BOTH ENTITY-SET families answer an
/// id they hold no record for with: the MISSING-RESOURCE refusal this service models
/// — HTTP 404, the `ResourceNotFoundException` class in the body's `__type` and its
/// `type` member and in the `x-amzn-errortype` header an SDK resolves the error shape
/// from — carrying the entity sets' one fixed sentence.
///
/// It differs from the uploaded lists' refusal ([`assert_absence_refusal`]) in the
/// CLAIM it makes and not only in the sentence: a resource the service does not hold
/// is answered under the 404 shape this service models for exactly that, never under
/// the 400 an unacceptable request earns, so a caller's not-found branch fires and a
/// deletion waiter reads a confirmed removal as success. The shape is widened onto
/// each entity-set operation's error channel with `#[operation_error]`'s
/// `extra_errors`, because the operations' own `errors` lists omit it.
pub(crate) fn assert_entity_set_absent(case: &str, status: u16, body: &Value, id: &str) {
    assert_not_found_refusal(case, status, body, id, ENTITY_SET_NOT_FOUND_MESSAGE);
}

/// Assert `status`/`body` is the MISSING-RESOURCE refusal this service answers an
/// identifier that resolves to no resource with, carrying `expected_message`: HTTP
/// 404, the `ResourceNotFoundException` class in the body's `__type` and its `type`
/// member, the same shape in `x-amzn-errortype`, and a fixed sentence that names
/// neither the member nor the caller's value.
pub(crate) fn assert_not_found_refusal(
    case: &str,
    status: u16,
    body: &Value,
    id: &str,
    expected_message: &str,
) {
    assert_eq!(
        status, 404,
        "case {case:?}: expected 404, got {status} {body:?}"
    );
    let class = error_code(body);
    assert_eq!(
        class, RESOURCE_NOT_FOUND_EXCEPTION,
        "case {case:?}: expected the {RESOURCE_NOT_FOUND_EXCEPTION} class, got {class:?} {body:?}"
    );
    assert_eq!(
        body["type"].as_str().unwrap_or_default(),
        RESOURCE_NOT_FOUND_EXCEPTION,
        "case {case:?}: expected the class in the body's type member, got {body:?}"
    );
    let shape = error_shape(body);
    assert_eq!(
        shape, RESOURCE_NOT_FOUND_EXCEPTION,
        "case {case:?}: expected the {RESOURCE_NOT_FOUND_EXCEPTION} shape in x-amzn-errortype, \
         got {shape:?} {body:?}"
    );
    let message = body["message"].as_str().unwrap_or_default();
    assert_eq!(
        message, expected_message,
        "case {case:?}: expected {expected_message:?}, got {message:?}"
    );
    assert!(
        !message.contains(id),
        "case {case:?}: the refusal must not echo the id {id:?}, got {message:?}"
    );
}

/// Read the entity set `set_id` of the family whose collection is `segment` until
/// that read is REFUSED, and assert the refusal is the entity sets' absence
/// ([`assert_entity_set_absent`]).
///
/// The wait ends on the CONDITION — the first read that is not a 200 — never on a
/// fixed pause, and [`SETTLE_DEADLINE`] is only the deadline past which the emulator
/// is considered broken. An entity set a delete took away, like an id the detector
/// never held at all, is refused by the FIRST read, so this is the confirmation loop
/// a client runs after a delete and it costs that case nothing.
pub(crate) async fn read_entity_set_until_absent(
    router: &Router,
    detector_id: &str,
    segment: &str,
    set_id: &str,
    case: &str,
) {
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = call(
            router,
            "GET",
            &format!("/detector/{detector_id}/{segment}/{set_id}"),
            None,
        )
        .await;
        if status != 200 {
            assert_entity_set_absent(case, status, &body, set_id);
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the read of {set_id} was never refused, last read {body:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert `status`/`body` is the one client rejection this service answers an
/// identifier it holds no resource for with, carrying `expected_message`: HTTP 400,
/// the `InvalidInputException` class in the body's `__type` and its `type` member,
/// the modelled `BadRequestException` envelope in `x-amzn-errortype`, and a fixed
/// sentence that names neither the member nor the caller's value.
pub(crate) fn assert_absence_refusal(
    case: &str,
    status: u16,
    body: &Value,
    id: &str,
    expected_message: &str,
) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} {body:?}"
    );
    let class = error_code(body);
    assert_eq!(
        class, INVALID_INPUT_EXCEPTION,
        "case {case:?}: expected the {INVALID_INPUT_EXCEPTION} class, got {class:?} {body:?}"
    );
    assert_eq!(
        body["type"].as_str().unwrap_or_default(),
        INVALID_INPUT_EXCEPTION,
        "case {case:?}: expected the class in the body's type member, got {body:?}"
    );
    let shape = error_shape(body);
    assert_eq!(
        shape, BAD_REQUEST_EXCEPTION,
        "case {case:?}: expected the {BAD_REQUEST_EXCEPTION} shape in x-amzn-errortype, got \
         {shape:?} {body:?}"
    );
    let message = body["message"].as_str().unwrap_or_default();
    assert_eq!(
        message, expected_message,
        "case {case:?}: expected {expected_message:?}, got {message:?}"
    );
    assert!(
        !message.contains(id),
        "case {case:?}: the refusal must not echo the id {id:?}, got {message:?}"
    );
}

/// What a delete LEAVES on the id it named — the one way the four families differ
/// in what a read answers afterwards.
#[derive(Clone, Copy)]
enum AfterDelete {
    /// The record is RETAINED and still readable on its own id: `accepted` are the
    /// statuses a read may report straight after the delete (one member for a family
    /// whose removal is synchronous, the transitional one and the terminal one for a
    /// family whose clock settles it) and `settled` the one it ends on.
    Readable {
        accepted: &'static [&'static str],
        settled: &'static str,
    },
    /// Nothing: the delete takes the record out of the store, so the id names no
    /// resource from the instant that delete answers and every later call carrying
    /// it — the read as much as a second delete — is the family's absence refusal.
    Gone,
}

/// How a family refuses an id it holds no record for.
#[derive(Clone, Copy)]
enum Absence {
    /// The client rejection this service answers under the `InvalidInputException`
    /// class in the `BadRequestException` envelope, carrying this sentence.
    Classified(&'static str),
    /// The missing-resource refusal this service answers under HTTP 404 and the
    /// modelled `ResourceNotFoundException`, carrying this sentence.
    NotFound(&'static str),
}

/// One set family: the route it hangs off a detector, the members its create and its
/// listing report, and what its delete leaves readable.
struct Family {
    case: &'static str,
    /// The URI segment naming the family's collection under
    /// `/detector/{DetectorId}`.
    segment: &'static str,
    /// The response member the create reports the minted id in.
    id_member: &'static str,
    /// The response member the listing reports the family's ids in.
    ids_member: &'static str,
    /// A member of this family's `*Format` enum — each family models the same six
    /// (`smithy_query(shape="IpSetFormat")`), so the row varies it to show the rule
    /// does not depend on the format a set was created with.
    format: &'static str,
    /// The member of this family's own status enum a set GuardDuty is using settles
    /// on.
    active_status: &'static str,
    /// The member of this family's own status enum a set GuardDuty is not using
    /// settles on.
    inactive_status: &'static str,
    /// What the family's own read answers on the id once the delete is served.
    after_delete: AfterDelete,
    /// Whether this family enforces the entity-set id alphabet on the identifier
    /// before resolving it, so a value outside that alphabet is a constraint
    /// violation rather than an absence.
    constrains_id_form: bool,
    /// How this family refuses an identifier it holds no record for.
    absence: Absence,
}

/// Every detector-scoped set family. The two uploaded lists RETAIN a readable record
/// when a delete is served, reporting the delete member of their own status enum,
/// while the two entity sets keep NOTHING: their record leaves the store, so the id
/// stops resolving at once. They differ too in how an id they hold no record for is
/// refused — the uploaded lists' classified 400 against the entity sets' modelled 404
/// — in the sentence it earns, and in whether that id's form is constrained.
fn families() -> Vec<Family> {
    vec![
        Family {
            case: "ipset",
            segment: "ipset",
            id_member: "ipSetId",
            ids_member: "ipSetIds",
            format: "TXT",
            active_status: IP_SET_ACTIVE,
            inactive_status: IP_SET_INACTIVE,
            after_delete: AfterDelete::Readable {
                accepted: &[IP_SET_DELETED],
                settled: IP_SET_DELETED,
            },
            constrains_id_form: false,
            absence: Absence::Classified(NO_SUCH_RESOURCE_MESSAGE),
        },
        Family {
            case: "threatintelset",
            segment: "threatintelset",
            id_member: "threatIntelSetId",
            ids_member: "threatIntelSetIds",
            format: "STIX",
            active_status: THREAT_INTEL_SET_ACTIVE,
            inactive_status: THREAT_INTEL_SET_INACTIVE,
            after_delete: AfterDelete::Readable {
                accepted: &[THREAT_INTEL_SET_DELETED],
                settled: THREAT_INTEL_SET_DELETED,
            },
            constrains_id_form: false,
            absence: Absence::Classified(NO_SUCH_RESOURCE_MESSAGE),
        },
        Family {
            case: "threatentityset",
            segment: "threatentityset",
            id_member: "threatEntitySetId",
            ids_member: "threatEntitySetIds",
            // A format no cited case used, to show the rule is indifferent to it.
            format: "ALIEN_VAULT",
            active_status: ENTITY_SET_ACTIVE,
            inactive_status: ENTITY_SET_INACTIVE,
            after_delete: AfterDelete::Gone,
            constrains_id_form: true,
            absence: Absence::NotFound(ENTITY_SET_NOT_FOUND_MESSAGE),
        },
        Family {
            case: "trustedentityset",
            segment: "trustedentityset",
            id_member: "trustedEntitySetId",
            ids_member: "trustedEntitySetIds",
            format: "PROOF_POINT",
            active_status: ENTITY_SET_ACTIVE,
            inactive_status: ENTITY_SET_INACTIVE,
            after_delete: AfterDelete::Gone,
            constrains_id_form: true,
            absence: Absence::NotFound(ENTITY_SET_NOT_FOUND_MESSAGE),
        },
    ]
}

impl Family {
    /// The settled member of this family's status enum a create that did or did not
    /// ask GuardDuty to use the set ends up on.
    fn settled_status(&self, activate: bool) -> &'static str {
        if activate {
            self.active_status
        } else {
            self.inactive_status
        }
    }

    /// Read `set_id` until its reported `Status` is `want`, or until
    /// [`SETTLE_DEADLINE`] has passed — the CONDITION ends the wait, never a fixed
    /// pause. Answers the body of the read that saw it, or `None` once the service
    /// has stopped holding the record: that read is the family's absence refusal, so
    /// a wait cannot outlive the record it is waiting on.
    async fn read_until_status(
        &self,
        router: &Router,
        detector_id: &str,
        set_id: &str,
        want: &str,
        case: &str,
    ) -> Option<Value> {
        let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, body) = self.get(router, detector_id, set_id).await;
            if status != 200 {
                self.assert_absent(case, status, &body, set_id);
                return None;
            }
            if body["status"].as_str() == Some(want) {
                return Some(body);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: {set_id} never reached {want}, last read {body:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    fn assert_absent(&self, case: &str, status: u16, body: &Value, id: &str) {
        match self.absence {
            Absence::Classified(message) => {
                assert_absence_refusal(case, status, body, id, message);
            }
            Absence::NotFound(message) => {
                assert_not_found_refusal(case, status, body, id, message);
            }
        }
    }

    /// Assert how this family refuses `id`. An id outside the alphabet an entity-set
    /// id is constrained to is a CONSTRAINT violation on the two entity-set
    /// families, decided from the request before anything is resolved; everything
    /// else, and every form on the uploaded lists, is the family's own absence
    /// refusal.
    fn assert_refused(&self, case: &str, status: u16, body: &Value, id: &str, well_formed: bool) {
        if self.constrains_id_form && !well_formed {
            assert_entity_set_id_constraint_violation(case, status, body, self.id_member, id);
        } else {
            self.assert_absent(case, status, body, id);
        }
    }

    async fn create(&self, router: &Router, detector_id: &str, name: &str, activate: bool) -> (u16, Value) {
        call(
            router,
            "POST",
            &format!("/detector/{detector_id}/{}", self.segment),
            Some(json!({
                "name": name,
                "format": self.format,
                "location": "s3://guardduty-lists/set.txt",
                "activate": activate,
            })),
        )
        .await
    }

    async fn created(&self, router: &Router, detector_id: &str, name: &str, activate: bool) -> String {
        let (status, body) = self.create(router, detector_id, name, activate).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the create to answer 200, got {status} {body:?}",
            self.case
        );
        body[self.id_member]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected a {} in {body:?}",
                    self.case, self.id_member
                )
            })
            .to_string()
    }

    async fn get(&self, router: &Router, detector_id: &str, set_id: &str) -> (u16, Value) {
        call(
            router,
            "GET",
            &format!("/detector/{detector_id}/{}/{set_id}", self.segment),
            None,
        )
        .await
    }

    async fn delete(&self, router: &Router, detector_id: &str, set_id: &str) -> (u16, Value) {
        call(
            router,
            "DELETE",
            &format!("/detector/{detector_id}/{}/{set_id}", self.segment),
            None,
        )
        .await
    }

    async fn list(&self, router: &Router, detector_id: &str) -> Vec<String> {
        let (status, body) = call(
            router,
            "GET",
            &format!("/detector/{detector_id}/{}", self.segment),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the listing to answer 200, got {status} {body:?}",
            self.case
        );
        body[self.ids_member]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The detector's own `UpdatedAt`, as `GetDetector` reports it.
async fn detector_updated_at(router: &Router, detector_id: &str, case: &str) -> Value {
    let (status, body) = call(router, "GET", &format!("/detector/{detector_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected get-detector to answer 200, got {status} {body:?}"
    );
    body["updatedAt"].clone()
}

/// The statuses a set can be in when the delete arrives. The delete's answer, and
/// what it leaves behind, must not depend on which.
fn arrival_rows() -> Vec<(&'static str, bool, bool)> {
    vec![
        ("a set in use", true, true),
        ("a set stored unused", false, true),
        ("a set still in its create's transition", true, false),
    ]
}

// ---------------------------------------------------------------------------
// Rules 1-3: a delete completes, and the id it deleted is afterwards refused.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_delete_completes_and_the_deleted_id_is_refused_afterwards() {
    for family in families() {
        for (arrival, activate, settle_first) in arrival_rows() {
            let case = format!("{} {arrival}", family.case);
            let router = new_router();
            let detector_id = enabled_detector(&router).await;
            let set_id = family
                .created(&router, &detector_id, "deleted_set-1", activate)
                .await;
            if settle_first {
                let settled = family
                    .read_until_status(
                        &router,
                        &detector_id,
                        &set_id,
                        family.settled_status(activate),
                        &case,
                    )
                    .await;
                assert!(
                    settled.is_some(),
                    "case {case:?}: a set nothing deleted must stay readable until it settles"
                );
            }

            let (status, body) = family.delete(&router, &detector_id, &set_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the delete to answer the modelled 200, got {status} \
                 {body:?}"
            );
            let after_first_delete = detector_updated_at(&router, &detector_id, &case).await;

            // Rule 1: what the delete left on the id, which is the family's own.
            match family.after_delete {
                // The record is still READABLE on its own id, reporting the status
                // the delete put it in and everything the create stored.
                AfterDelete::Readable { accepted, settled } => {
                    let (status, body) = family.get(&router, &detector_id, &set_id).await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: a deleted set stays readable while its record is held, \
                         got {status} {body:?}"
                    );
                    let reported = body["status"].as_str().unwrap_or_default().to_string();
                    assert!(
                        accepted.contains(&reported.as_str()),
                        "case {case:?}: expected one of {accepted:?} straight after the delete, \
                         got {body:?}"
                    );
                    // The read reports what the create stored: the delete moved the
                    // status and nothing else.
                    assert_eq!(
                        body["name"].as_str().unwrap_or_default(),
                        "deleted_set-1",
                        "case {case:?}: a deleted record must still report the stored name, got \
                         {body:?}"
                    );

                    // Rule 3: a second delete is the family's absence refusal.
                    let (status, body) = family.delete(&router, &detector_id, &set_id).await;
                    family.assert_absent(&case, status, &body, &set_id);

                    // The record settles on the terminal member of its status enum
                    // and stays there, still reporting what the create stored — so a
                    // later read agrees with the first and nothing walks a deleted
                    // set back.
                    let body = family
                        .read_until_status(&router, &detector_id, &set_id, settled, &case)
                        .await
                        .unwrap_or_else(|| {
                            panic!(
                                "case {case:?}: a deleted set must settle on {settled} while its \
                                 record is held"
                            )
                        });
                    assert_eq!(
                        body["name"].as_str().unwrap_or_default(),
                        "deleted_set-1",
                        "case {case:?}: a settled deletion still reports the stored name, got \
                         {body:?}"
                    );
                    // A later read either still reports that terminal status or, in a
                    // family that lets the clock take the retained record away, is the
                    // family's absence refusal. What it must never be is anything
                    // else: nothing walks a deleted set back into another status.
                    let (status, body) = family.get(&router, &detector_id, &set_id).await;
                    if status == 200 {
                        assert_eq!(
                            body["status"].as_str().unwrap_or_default(),
                            settled,
                            "case {case:?}: {settled} is terminal, got {body:?}"
                        );
                    } else {
                        family.assert_absent(&case, status, &body, &set_id);
                    }
                }
                // The record is GONE, so the very first read after the delete is the
                // family's absence refusal, and so is every read after it: nothing is
                // left to report, and no later call brings the set back.
                AfterDelete::Gone => {
                    let (status, body) = family.get(&router, &detector_id, &set_id).await;
                    family.assert_absent(&case, status, &body, &set_id);

                    // Rule 3: a second delete is that same refusal.
                    let (status, body) = family.delete(&router, &detector_id, &set_id).await;
                    family.assert_absent(&case, status, &body, &set_id);

                    // And the id stays absent: a read after the refused delete is
                    // refused the same way, so nothing the refusals touched revived
                    // the record.
                    let (status, body) = family.get(&router, &detector_id, &set_id).await;
                    family.assert_absent(&case, status, &body, &set_id);
                }
            }

            // Rule 3: neither the refused read nor the refused delete moved the
            // detector's own `UpdatedAt`.
            let after_second_delete = detector_updated_at(&router, &detector_id, &case).await;
            assert_eq!(
                after_second_delete, after_first_delete,
                "case {case:?}: a refused second delete must not move the detector's updatedAt, \
                 expected {after_first_delete:?}, got {after_second_delete:?}"
            );

            // Rule 4: the collection stops naming it.
            let listed = family.list(&router, &detector_id).await;
            assert!(
                !listed.contains(&set_id),
                "case {case:?}: the listing must stop naming the deleted set, got {listed:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 2: an id no create ever minted gets the same refusal as a deleted one.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_id_the_detector_never_held_is_refused_the_same_way() {
    for family in families() {
        let case = family.case.to_string();
        let router = new_router();
        let detector_id = enabled_detector(&router).await;
        // A live set of the same family, so the refusals below are about the id in
        // the request and not about an empty collection.
        let live = family
            .created(&router, &detector_id, "live_set-1", false)
            .await;

        // The rows differ along the FORM of the id: one this service could have
        // minted, one that is far too short to be one, and one with characters a
        // minted id never carries. The last is outside the alphabet an ENTITY-SET id
        // is constrained to, so those two families answer it with the constraint
        // violation their own suite pins rather than with an absence; the uploaded
        // lists answer their one absence sentence whatever the form.
        for (form, absent, well_formed) in [
            ("well-formed but never minted", ABSENT_SET_ID, true),
            ("too short to be an id", "abc", true),
            ("characters an id never carries", "not-a-set-id!", false),
        ] {
            let row = format!("{case}: {form}");
            let (status, body) = family.get(&router, &detector_id, absent).await;
            family.assert_refused(&row, status, &body, absent, well_formed);

            let (status, body) = family.delete(&router, &detector_id, absent).await;
            family.assert_refused(&row, status, &body, absent, well_formed);

            // The refusals touched nothing: the live set is still there.
            let (status, body) = family.get(&router, &detector_id, &live).await;
            assert_eq!(
                status, 200,
                "case {row:?}: the live set must be untouched, got {status} {body:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 4: the name a deleted set held is free again.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_deleted_sets_name_can_be_created_again() {
    for family in families() {
        let case = family.case.to_string();
        let router = new_router();
        let detector_id = enabled_detector(&router).await;
        let name = "recreated_set-1";

        let first = family.created(&router, &detector_id, name, true).await;
        let (status, body) = family.delete(&router, &detector_id, &first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the delete to answer 200, got {status} {body:?}"
        );

        // The slot the deleted set held is free, so the same name is accepted again —
        // and it is a DIFFERENT resource, with an id of its own.
        let second = family.created(&router, &detector_id, name, true).await;
        assert_ne!(
            second, first,
            "case {case:?}: a re-create must mint a new id, got {second:?} twice"
        );
        let listed = family.list(&router, &detector_id).await;
        assert!(
            listed.contains(&second) && !listed.contains(&first),
            "case {case:?}: the listing must name only the live set, got {listed:?}"
        );

        let (status, body) = family.get(&router, &detector_id, &second).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the re-created set must be readable, got {status} {body:?}"
        );
        assert_eq!(
            body["name"].as_str().unwrap_or_default(),
            name,
            "case {case:?}: the re-created set must report the name it was created with, got \
             {body:?}"
        );
    }
}
