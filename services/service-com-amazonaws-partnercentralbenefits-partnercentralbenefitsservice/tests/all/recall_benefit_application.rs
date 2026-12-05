// SPDX-License-Identifier: CC0-1.0

//! `RecallBenefitApplication`, end to end over the wire.
//!
//! Every assertion goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target:
//! PartnerCentralBenefitsService.RecallBenefitApplication` — and every effect is read
//! back through `GetBenefitApplication` and `ListBenefitApplications`, so what these
//! tests pin is the emulator's HTTP behaviour on the persisted record.
//!
//! The rule under test: a recall takes a SUBMITTED application that AWS has not finished
//! with back to draft (`PENDING_SUBMISSION`), records the required `Reason` as its
//! `StatusReason` and advances its revision and `UpdatedAt`; from any other status it is
//! a `ConflictException`, for an identifier naming no application a
//! `ResourceNotFoundException`, and a retry carrying the `ClientToken` of the recall
//! still in effect changes nothing.
//!
//! The tests are tables whose rows differ along what that rule generalises over: which
//! catalog the application lives in, which form its `Identifier` is given in, whether a
//! `ClientToken` is supplied, the shape of the `Reason`, and which status the application
//! is recalled from.
//!
//! The second rule under test, which is the order the two answers above are given in: a
//! bound this service puts on a member the model constrains NOT AT ALL is the emulator's
//! own and no refusal the modelled service has, so it is answered only after every refusal
//! the modelled service owns for that request — the gates on the stored record included,
//! since the application's STATUS answers the modelled `ConflictException` and the lookup
//! the modelled `ResourceNotFoundException`. This operation owns two such bounds (the model
//! types `Reason` and `ClientToken` as bare `String`s here), and their rows span each
//! bounded member, each end of each bound, the character width of the value, and every
//! modelled `BenefitApplicationStatus` — recallable ones included, where the gates pass and
//! the bound itself is what answers, so the table pins a decision and not a constant.

use serde_json::{json, Value};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::ops::types::BENEFIT_APPLICATION_STATUS_VALUES;
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::state::{
    MAX_CLIENT_TOKEN_LEN, MAX_STATUS_REASON_LEN, MIN_CLIENT_TOKEN_LEN, MIN_STATUS_REASON_LEN,
    RECALLABLE_STATUSES, SEEDED_CATALOGS, STATUS_ACTION_REQUIRED, STATUS_CANCELED,
    STATUS_IN_REVIEW, STATUS_PENDING_SUBMISSION, VALIDATION_REASON_FIELD,
};

use crate::application_status_gates::reach;
use crate::benefit_application_lifecycle::{
    error_code, instant, text, Harness, ACCOUNT, CATALOG, REGION,
};
use crate::service_error_rules::{
    assert_validation_invariants, clause, message_of, one, UNKNOWN_APPLICATION,
};

/// Which form of the modelled `BenefitApplicationIdentifier`
/// (`^(arn:.+|benappl-[0-9a-z]{14})$`) a row names the application by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdentifierForm {
    BareId,
    Arn,
}

/// The id of the first `ACTIVE` benefit of `catalog` — the benefit every application
/// below applies for.
async fn active_benefit_id(harness: &Harness, catalog: &str) -> String {
    text(catalog, &harness.active_benefit_of(catalog).await, "Id")
}

/// Read one application of any catalog back, asserting the read succeeded.
async fn read(harness: &Harness, case: &str, catalog: &str, identifier: &str) -> Value {
    harness.get_in(case, catalog, identifier).await
}

/// Create one application in `catalog` and return `(id, arn)`.
pub(crate) async fn seed(
    harness: &Harness,
    case: &str,
    catalog: &str,
    token: &str,
) -> (String, String) {
    let benefit_id = active_benefit_id(harness, catalog).await;
    let created = harness
        .create(
            case,
            &json!({
                "Catalog": catalog,
                "ClientToken": token,
                "BenefitIdentifier": benefit_id,
                "Name": "recall-subject",
            }),
        )
        .await;
    (text(case, &created, "Id"), text(case, &created, "Arn"))
}

/// Submit one application, which must succeed and leave it `IN_REVIEW`.
pub(crate) async fn submit(harness: &Harness, case: &str, catalog: &str, identifier: &str) {
    harness
        .ok(
            case,
            "SubmitBenefitApplication",
            &json!({ "Catalog": catalog, "Identifier": identifier }),
        )
        .await;
    let submitted = read(harness, case, catalog, identifier).await;
    assert_eq!(
        submitted["Status"],
        json!(STATUS_IN_REVIEW),
        "case {case:?}: a submitted application must be {STATUS_IN_REVIEW}, got {submitted:?}"
    );
}

/// One recall request body.
pub(crate) fn recall_body(
    catalog: &str,
    identifier: &str,
    reason: &str,
    token: Option<&str>,
) -> Value {
    let mut body = json!({
        "Catalog": catalog,
        "Identifier": identifier,
        "Reason": reason,
    });
    if let Some(token) = token {
        body["ClientToken"] = json!(token);
    }
    body
}

/// A recall returns a submitted application to draft, records its `Reason` as the
/// `StatusReason`, and advances the revision and `UpdatedAt` — whichever catalog it lives
/// in, whichever identifier form names it, with or without a `ClientToken`.
///
/// The rows are every seeded catalog (`SEEDED_CATALOGS`, so the set cannot drift from the
/// store) crossed with both identifier forms the modelled pattern admits and both
/// `ClientToken` states, each with a differently shaped `Reason`.
#[tokio::test]
async fn recall_returns_a_submitted_application_to_draft() {
    let harness = Harness::new();

    // The `Reason` member is an unconstrained `String`, so the rows span its shapes: one
    // character, a sentence, non-ASCII text, and a long reason.
    let reasons: [&str; 4] = [
        "x",
        "the partner found an error in the submitted figures",
        "montant incorrect — données à revoir ✓",
        "needs rework: the attached plan is the wrong revision and the requested amount \
         has to be recalculated before AWS reviews it again",
    ];

    let mut row = 0usize;
    for catalog in SEEDED_CATALOGS {
        for form in [IdentifierForm::BareId, IdentifierForm::Arn] {
            for token in [Some("tok-recall"), None] {
                let case = format!("{catalog}, {form:?}, token {token:?}");
                let reason = reasons[row % reasons.len()];
                let token = token.map(|base| format!("{base}-{row}"));
                row += 1;

                let (id, arn) = seed(&harness, &case, catalog, &format!("tok-seed-{row}")).await;
                let identifier = match form {
                    IdentifierForm::BareId => id.clone(),
                    IdentifierForm::Arn => arn.clone(),
                };
                submit(&harness, &case, catalog, &identifier).await;
                let before = read(&harness, &case, catalog, &identifier).await;

                harness
                    .ok(
                        &case,
                        "RecallBenefitApplication",
                        &recall_body(catalog, &identifier, reason, token.as_deref()),
                    )
                    .await;

                let after = read(&harness, &case, catalog, &identifier).await;
                assert_eq!(
                    after["Status"],
                    json!(STATUS_PENDING_SUBMISSION),
                    "case {case:?}: a recalled application must be {STATUS_PENDING_SUBMISSION}, got {after:?}"
                );
                assert_eq!(
                    after["StatusReason"],
                    json!(reason),
                    "case {case:?}: the recall reason must be stored as StatusReason, got {after:?}"
                );
                assert_ne!(
                    text(&case, &after, "Revision"),
                    text(&case, &before, "Revision"),
                    "case {case:?}: a recall must advance the revision, got {after:?}"
                );
                assert!(
                    instant(&case, &after, "UpdatedAt") > instant(&case, &before, "UpdatedAt"),
                    "case {case:?}: a recall must advance UpdatedAt, got {after:?}"
                );
                assert_eq!(
                    after["Id"],
                    json!(id),
                    "case {case:?}: a recall must not move the application, got {after:?}"
                );
                assert_eq!(
                    after["CreatedAt"], before["CreatedAt"],
                    "case {case:?}: a recall must not change CreatedAt, got {after:?}"
                );

                // The transition is observable through the listing, not only the read.
                let listed = harness
                    .ok(
                        &case,
                        "ListBenefitApplications",
                        &json!({ "Catalog": catalog, "Status": [STATUS_PENDING_SUBMISSION] }),
                    )
                    .await;
                let ids: Vec<String> = listed["BenefitApplicationSummaries"]
                    .as_array()
                    .unwrap_or(&Vec::new())
                    .iter()
                    .map(|summary| text(&case, summary, "Id"))
                    .collect();
                assert!(
                    ids.contains(&id),
                    "case {case:?}: the {STATUS_PENDING_SUBMISSION} filter must report the recalled application {id:?}, got {listed:?}"
                );

                // Draft again means submittable again: the cycle repeats, and the second
                // recall replaces the first one's StatusReason.
                submit(&harness, &case, catalog, &identifier).await;
                let resubmitted = read(&harness, &case, catalog, &identifier).await;
                harness
                    .ok(
                        &case,
                        "RecallBenefitApplication",
                        &recall_body(
                            catalog,
                            &identifier,
                            "recalled a second time",
                            Some(&format!("tok-recall-again-{row}")),
                        ),
                    )
                    .await;
                let twice = read(&harness, &case, catalog, &identifier).await;
                assert_eq!(
                    twice["Status"],
                    json!(STATUS_PENDING_SUBMISSION),
                    "case {case:?}: a second recall must return the application to draft, got {twice:?}"
                );
                assert_eq!(
                    twice["StatusReason"],
                    json!("recalled a second time"),
                    "case {case:?}: the second recall's reason must replace the first's, got {twice:?}"
                );
                assert!(
                    instant(&case, &twice, "UpdatedAt")
                        >= instant(&case, &resubmitted, "UpdatedAt"),
                    "case {case:?}: a second recall must not move UpdatedAt backwards, got {twice:?}"
                );
            }
        }
    }
}

/// A recall is refused from every status that is not a submitted, non-terminal one, and
/// the refused request changes nothing.
///
/// The reachable rows are the statuses this emulator's own operations produce: a
/// never-submitted application, one already recalled (with and without a token), and a
/// cancelled one. The modelled set itself is checked against
/// `BENEFIT_APPLICATION_STATUS_VALUES` so the rule covers the statuses AWS's review
/// workflow produces and no operation here can reach.
#[tokio::test]
async fn recall_is_refused_from_a_status_that_is_not_submitted() {
    // The recallable set, from the operation's own documentation ("Recalls a SUBMITTED
    // benefit application, returning it to draft status") over the six values of
    // `BenefitApplicationStatus` (`BENEFIT_APPLICATION_STATUS_VALUES`): a submitted
    // application is one AWS still holds, so `ACTION_REQUIRED` and `IN_REVIEW` are
    // recallable while `PENDING_SUBMISSION` (never submitted) and the terminal
    // `APPROVED`, `REJECTED`, `CANCELED` are not.
    let recallable: [&str; 2] = [STATUS_ACTION_REQUIRED, STATUS_IN_REVIEW];
    for status in BENEFIT_APPLICATION_STATUS_VALUES {
        assert_eq!(
            RECALLABLE_STATUSES.contains(status),
            recallable.contains(status),
            "case {status:?}: expected recallable == {}, got {}",
            recallable.contains(status),
            RECALLABLE_STATUSES.contains(status)
        );
    }

    let harness = Harness::new();

    // (case, how many submits before the recall under test, whether a prior recall ran,
    //  whether the application is cancelled first)
    let rows: [(&str, bool, Option<&str>, bool); 4] = [
        ("never submitted", false, None, false),
        ("already recalled, with a token", true, Some("tok-prior"), false),
        ("already recalled, tokenless", true, None, false),
        ("cancelled", false, None, true),
    ];

    for (row, (case, submit_first, prior_recall_token, cancel_first)) in rows.iter().enumerate() {
        let (id, _) = seed(&harness, case, CATALOG, &format!("tok-conflict-seed-{row}")).await;
        if *submit_first {
            submit(&harness, case, CATALOG, &id).await;
            harness
                .ok(
                    case,
                    "RecallBenefitApplication",
                    &recall_body(CATALOG, &id, "the first recall", *prior_recall_token),
                )
                .await;
        }
        if *cancel_first {
            harness
                .ok(
                    case,
                    "CancelBenefitApplication",
                    &json!({
                        "Catalog": CATALOG,
                        "ClientToken": format!("tok-conflict-cancel-{row}"),
                        "Identifier": id,
                        "Reason": "withdrawn",
                    }),
                )
                .await;
        }
        let before = read(&harness, case, CATALOG, &id).await;

        let (status, out) = harness
            .call(
                "RecallBenefitApplication",
                &recall_body(
                    CATALOG,
                    &id,
                    "recall it anyway",
                    Some(&format!("tok-conflict-{row}")),
                ),
            )
            .await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected 409 recalling a {:?} application, got {status} {out:?}",
            before["Status"]
        );
        assert_eq!(
            error_code(&out),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {out:?}"
        );

        let after = read(&harness, case, CATALOG, &id).await;
        assert_eq!(
            after["Status"], before["Status"],
            "case {case:?}: a refused recall must not move the status, got {after:?}"
        );
        assert_eq!(
            after["Revision"], before["Revision"],
            "case {case:?}: a refused recall must not advance the revision, got {after:?}"
        );
        assert_eq!(
            after["StatusReason"], before["StatusReason"],
            "case {case:?}: a refused recall must not record its reason, got {after:?}"
        );
        assert_eq!(
            instant(case, &after, "UpdatedAt"),
            instant(case, &before, "UpdatedAt"),
            "case {case:?}: a refused recall must not advance UpdatedAt, got {after:?}"
        );
    }

    // The cancelled row above also pins the terminal direction: a cancel after a recall
    // is still accepted, and the recalled application is cancellable.
    let (id, _) = seed(&harness, "recalled then cancelled", CATALOG, "tok-terminal").await;
    submit(&harness, "recalled then cancelled", CATALOG, &id).await;
    harness
        .ok(
            "recalled then cancelled",
            "RecallBenefitApplication",
            &recall_body(CATALOG, &id, "pulled back", Some("tok-terminal-recall")),
        )
        .await;
    harness
        .ok(
            "recalled then cancelled",
            "CancelBenefitApplication",
            &json!({
                "Catalog": CATALOG,
                "ClientToken": "tok-terminal-cancel",
                "Identifier": id,
            }),
        )
        .await;
    let cancelled = read(&harness, "recalled then cancelled", CATALOG, &id).await;
    assert_eq!(
        cancelled["Status"],
        json!(STATUS_CANCELED),
        "case \"recalled then cancelled\": a recalled application must still be cancellable, got {cancelled:?}"
    );
}

/// An `Identifier` that satisfies the modelled pattern but names no application of the
/// catalog is a 404; one outside the pattern, and a `Catalog` outside its own pattern,
/// never reach the handler and are a 400.
#[tokio::test]
async fn recall_refuses_an_identifier_naming_no_application() {
    let harness = Harness::new();
    let (id, arn) = seed(&harness, "seed", CATALOG, "tok-missing-seed").await;
    submit(&harness, "seed", CATALOG, &id).await;

    // Each row differs from the stored identifier in exactly one field, so a 404 cannot
    // come from an identifier that happens to be malformed.
    let unknown: Vec<(&str, String, &str)> = vec![
        (
            "an id nothing was minted for",
            "benappl-00000000000000".to_string(),
            CATALOG,
        ),
        (
            "an ARN of another region",
            arn.replace(REGION, "eu-west-1"),
            CATALOG,
        ),
        (
            "an ARN of another account",
            arn.replace(ACCOUNT, "123456789012"),
            CATALOG,
        ),
        (
            "an ARN of another partition",
            arn.replace("arn:aws:", "arn:aws-cn:"),
            CATALOG,
        ),
        ("the right ARN in the wrong catalog", arn.clone(), "Sandbox"),
        ("the right id in the wrong catalog", id.clone(), "Sandbox"),
        (
            "a catalog the service does not serve",
            id.clone(),
            "not-a-real-catalog",
        ),
    ];

    for (case, identifier, catalog) in unknown {
        let (status, out) = harness
            .call(
                "RecallBenefitApplication",
                &recall_body(catalog, &identifier, "recall the unknown", Some("tok-missing")),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404 for {identifier:?} in {catalog:?}, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {out:?}"
        );
    }

    // The submitted application is untouched by every refusal above.
    let still = read(&harness, "seed", CATALOG, &id).await;
    assert_eq!(
        still["Status"],
        json!(STATUS_IN_REVIEW),
        "case \"seed\": a refused recall must leave the real application submitted, got {still:?}"
    );

    // An identifier outside the modelled `BenefitApplicationIdentifier` pattern, and a
    // catalog outside `CatalogName`, are refused before the handler runs.
    let malformed: [(&str, Value); 5] = [
        (
            "identifier with punctuation",
            recall_body(CATALOG, "!!! not an identifier !!!", "why", None),
        ),
        (
            "identifier in the wrong case",
            recall_body(CATALOG, "benappl-SHOUTING00000", "why", None),
        ),
        ("empty identifier", recall_body(CATALOG, "", "why", None)),
        (
            "identifier that is only the ARN prefix",
            recall_body(CATALOG, "arn:", "why", None),
        ),
        (
            "catalog with a space",
            recall_body("bad catalog!", &id, "why", None),
        ),
    ];

    for (case, body) in malformed {
        let (status, out) = harness.call("RecallBenefitApplication", &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for {body:?}, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {out:?}"
        );
    }

    // `Reason` is required, so a recall without one is refused the same way.
    let (status, out) = harness
        .call(
            "RecallBenefitApplication",
            &json!({ "Catalog": CATALOG, "Identifier": id }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case \"no reason\": expected 400, got {status} {out:?}"
    );
    assert_eq!(
        error_code(&out),
        "ValidationException",
        "case \"no reason\": expected ValidationException, got {out:?}"
    );
}

/// `ClientToken` makes the recall idempotent: replaying the request that performed the
/// recall still in effect answers success and changes nothing, while a token whose recall
/// is no longer in effect — because the record was submitted again or changed — is
/// treated as a new request.
#[tokio::test]
async fn recall_is_idempotent_in_its_client_token() {
    let harness = Harness::new();
    let (id, _) = seed(&harness, "seed", CATALOG, "tok-idem-seed").await;
    submit(&harness, "seed", CATALOG, &id).await;

    let body = recall_body(CATALOG, &id, "retry me", Some("tok-idem"));
    harness
        .ok("first recall", "RecallBenefitApplication", &body)
        .await;
    let once = read(&harness, "first recall", CATALOG, &id).await;

    // Replaying the identical request two more times is the same one recall.
    for attempt in 1..=2 {
        let case = format!("retry {attempt}");
        harness.ok(&case, "RecallBenefitApplication", &body).await;
        let again = read(&harness, &case, CATALOG, &id).await;
        assert_eq!(
            again, once,
            "case {case:?}: a replayed recall must change nothing, got {again:?}"
        );
    }

    // A DIFFERENT token is a different request, and the application is no longer
    // recallable, so it conflicts.
    let (status, out) = harness
        .call(
            "RecallBenefitApplication",
            &recall_body(CATALOG, &id, "retry me", Some("tok-idem-other")),
        )
        .await;
    assert_eq!(
        status, 409,
        "case \"another token\": expected 409, got {status} {out:?}"
    );
    assert_eq!(
        error_code(&out),
        "ConflictException",
        "case \"another token\": expected ConflictException, got {out:?}"
    );

    // Once the application is submitted again, the first token's recall is no longer in
    // effect, so replaying it performs a NEW recall rather than answering as a retry.
    submit(&harness, "resubmitted", CATALOG, &id).await;
    let resubmitted = read(&harness, "resubmitted", CATALOG, &id).await;
    harness
        .ok("token reused after a resubmit", "RecallBenefitApplication", &body)
        .await;
    let reused = read(&harness, "token reused after a resubmit", CATALOG, &id).await;
    assert_eq!(
        reused["Status"],
        json!(STATUS_PENDING_SUBMISSION),
        "case \"token reused after a resubmit\": the recall must run again, got {reused:?}"
    );
    assert_ne!(
        text("token reused after a resubmit", &reused, "Revision"),
        text("resubmitted", &resubmitted, "Revision"),
        "case \"token reused after a resubmit\": the new recall must advance the revision, got {reused:?}"
    );

    // And a change to the record closes the window too: after an update, the token names
    // a recall that no longer describes the stored record, so the replay is a new request
    // against a draft application — which is not recallable.
    let updated = harness
        .ok(
            "updated after the recall",
            "UpdateBenefitApplication",
            &json!({
                "Catalog": CATALOG,
                "ClientToken": "tok-idem-update",
                "Identifier": id,
                "Revision": text("token reused after a resubmit", &reused, "Revision"),
                "Name": "reworked",
            }),
        )
        .await;
    let (status, out) = harness.call("RecallBenefitApplication", &body).await;
    assert_eq!(
        status, 409,
        "case \"replay after an update\": expected 409 once the record moved on, got {status} {out:?}"
    );
    assert_eq!(
        error_code(&out),
        "ConflictException",
        "case \"replay after an update\": expected ConflictException, got {out:?}"
    );
    let after_update = read(&harness, "replay after an update", CATALOG, &id).await;
    assert_eq!(
        after_update["Revision"],
        updated["Revision"],
        "case \"replay after an update\": the refused replay must leave the updated record alone, got {after_update:?}"
    );
}

// ---------------------------------------------------------------------------
// A bound this service OWNS answers only once the record's own refusals have passed
// ---------------------------------------------------------------------------

/// The requirement a value past a length fails, written out here rather than read from the
/// service's own helper so the sentence itself is under test.
fn max_length(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The requirement a value below a length fails, the other end of that same sentence.
fn min_length(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The sentence the application lookup refuses with, written out here for the same reason:
/// the kind that was looked up, then the identifier the REQUEST named it with.
fn not_found(identifier: &str) -> String {
    format!("BenefitApplication `{identifier}` not found")
}

/// The sentence a status that admits no recall refuses with: the record, the status it is
/// in, and the change that status does not allow.
fn status_conflict(id: &str, status: &str) -> String {
    format!("benefit application {id} is {status}, so it cannot be recalled")
}

/// One recall that breaks a bound this service OWNS and nothing the model constrains.
struct OwnBound {
    case: String,
    /// The `Reason` the request carries.
    reason: String,
    /// The `ClientToken` the request carries, if any.
    token: Option<String>,
    /// The member path the refusal names once every modelled refusal has passed.
    member: &'static str,
    /// The requirement that refusal states.
    requirement: String,
}

/// One request per (bounded member, end of that member's bound) pair, each breaking the
/// bound by exactly one unit and satisfying every modelled constraint — the class the rule
/// covers for this operation.
///
/// `Reason` and `ClientToken` are bare `String`s on this input
/// (`smithy_query(query="operation",operation="RecallBenefitApplication")`), so every bound
/// below is this service's own: the reason is bounded by the member it is reported through
/// and the sibling input that writes the same stored member, the token by the `@length(min:
/// 1, max: 64)` the model gives every `ClientToken` it constrains. `suffix` keeps the rows
/// whose token is well formed distinct requests, so no row is read as a retry of another.
fn requests_breaking_a_bound_the_recall_owns(suffix: &str) -> Vec<OwnBound> {
    let well_formed = "the partner found an error in the submitted figures";
    vec![
        OwnBound {
            case: "a reason one character past the bound".to_string(),
            reason: "r".repeat(MAX_STATUS_REASON_LEN + 1),
            token: Some(format!("tok-own-bound-reason-{suffix}")),
            member: "reason",
            requirement: max_length(MAX_STATUS_REASON_LEN),
        },
        OwnBound {
            // The bound counts CHARACTERS, so a multi-byte reason of the same character
            // count is refused at the same place and no earlier.
            case: "a multi-byte reason one character past the bound".to_string(),
            reason: "é".repeat(MAX_STATUS_REASON_LEN + 1),
            token: None,
            member: "reason",
            requirement: max_length(MAX_STATUS_REASON_LEN),
        },
        OwnBound {
            case: "a reason far past the bound".to_string(),
            reason: "r".repeat(5 * MAX_STATUS_REASON_LEN),
            token: Some(format!("tok-own-bound-long-reason-{suffix}")),
            member: "reason",
            requirement: max_length(MAX_STATUS_REASON_LEN),
        },
        OwnBound {
            case: "an empty reason".to_string(),
            reason: String::new(),
            token: Some(format!("tok-own-bound-empty-reason-{suffix}")),
            member: "reason",
            requirement: min_length(MIN_STATUS_REASON_LEN),
        },
        OwnBound {
            case: "a client token one character past the bound".to_string(),
            reason: well_formed.to_string(),
            token: Some("t".repeat(MAX_CLIENT_TOKEN_LEN + 1)),
            member: "clientToken",
            requirement: max_length(MAX_CLIENT_TOKEN_LEN),
        },
        OwnBound {
            case: "an empty client token".to_string(),
            reason: well_formed.to_string(),
            token: Some(String::new()),
            member: "clientToken",
            requirement: min_length(MIN_CLIENT_TOKEN_LEN),
        },
    ]
}

/// The body one row sends.
fn own_bound_body(row: &OwnBound, catalog: &str, identifier: &str) -> Value {
    recall_body(catalog, identifier, &row.reason, row.token.as_deref())
}

/// Require this service's own refusal: 400 `ValidationException` whose message is the
/// envelope over the one clause naming the member and the requirement, with the
/// field-validation reason.
fn assert_own_bound_refused(case: &str, status: u16, out: &Value, member: &str, requirement: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400 from this service's own bound, got {status} with {out:?}"
    );
    assert_eq!(
        error_code(out),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {out:?}"
    );
    let message = message_of(out)
        .unwrap_or_else(|| panic!("case {case:?}: the refusal carries no Message: {out:?}"));
    assert_validation_invariants(case, &message);
    let expected = one(&clause(member, requirement));
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
    assert_eq!(
        out["Reason"],
        json!(VALIDATION_REASON_FIELD),
        "case {case:?}: expected the field-validation reason, got {out:?}"
    );
}

/// Require a modelled refusal: the status, the code and the exact sentence.
async fn assert_modelled_refusal(
    harness: &Harness,
    case: &str,
    body: &Value,
    expected: (u16, &str, &str),
) {
    let (http, out) = harness.call("RecallBenefitApplication", body).await;
    let (status, code, message) = expected;
    assert_eq!(
        http, status,
        "case {case:?}: expected the modelled {code}'s {status}, got {http} with {out:?}"
    );
    assert_eq!(
        error_code(&out),
        code,
        "case {case:?}: expected {code}, got {out:?}"
    );
    let served = message_of(&out)
        .unwrap_or_else(|| panic!("case {case:?}: the refusal carries no Message: {out:?}"));
    assert_eq!(
        served, message,
        "case {case:?}: expected {message:?}, got {served:?}"
    );
}

/// The application lookup outranks every bound this operation owns: a recall naming an
/// identifier that satisfies the modelled pattern and no stored application is answered
/// with the lookup's own 404 `ResourceNotFoundException` whatever content it carries —
/// identically to the same request carrying a well-formed reason and token, so the rows pin
/// an order rather than a constant.
///
/// The rows are every (bounded member, end of its bound) pair, crossed with every catalog
/// this service holds (`SEEDED_CATALOGS`, so the set cannot drift from the store).
#[tokio::test]
async fn the_application_lookup_outranks_a_bound_the_recall_owns() {
    let harness = Harness::new();
    for catalog in SEEDED_CATALOGS {
        for row in requests_breaking_a_bound_the_recall_owns(catalog) {
            let case = format!("{catalog}, {}", row.case);
            assert_modelled_refusal(
                &harness,
                &case,
                &own_bound_body(&row, catalog, UNKNOWN_APPLICATION),
                (
                    404,
                    "ResourceNotFoundException",
                    &not_found(UNKNOWN_APPLICATION),
                ),
            )
            .await;
        }
        // The same request with a well-formed reason and token: the same answer, which is
        // what makes the rows above a question about the ORDER.
        let case = format!("{catalog}, a well-formed recall of no application");
        assert_modelled_refusal(
            &harness,
            &case,
            &recall_body(
                catalog,
                UNKNOWN_APPLICATION,
                "recall the unknown",
                Some(&format!("tok-own-bound-control-{catalog}")),
            ),
            (
                404,
                "ResourceNotFoundException",
                &not_found(UNKNOWN_APPLICATION),
            ),
        )
        .await;
    }
}

/// The application's STATUS outranks them too: a recall aimed at a record whose status
/// admits no recall is answered with that record's 409 `ConflictException` even when the
/// content it carries breaks a bound this service owns — while the SAME bodies aimed at a
/// recallable record are answered by the bound itself, and neither refusal changes the
/// record.
///
/// The rows are every modelled `BenefitApplicationStatus`
/// (`BENEFIT_APPLICATION_STATUS_VALUES`, so the set cannot drift from the model) crossed
/// with every (bounded member, end of its bound) pair.
#[tokio::test]
async fn the_status_gate_outranks_a_bound_the_recall_owns() {
    let harness = Harness::new();
    for (index, status) in BENEFIT_APPLICATION_STATUS_VALUES.iter().enumerate() {
        let seed_case = format!("an application in {status}");
        let (id, _) = seed(
            &harness,
            &seed_case,
            CATALOG,
            &format!("tok-own-bound-seed-{index}"),
        )
        .await;
        reach(&harness, &seed_case, CATALOG, &id, status).await;
        let before = read(&harness, &seed_case, CATALOG, &id).await;

        for row in requests_breaking_a_bound_the_recall_owns(&format!("status-{index}")) {
            let case = format!("{status}, {}", row.case);
            let body = own_bound_body(&row, CATALOG, &id);
            if RECALLABLE_STATUSES.contains(status) {
                let (http, out) = harness.call("RecallBenefitApplication", &body).await;
                assert_own_bound_refused(&case, http, &out, row.member, &row.requirement);
            } else {
                assert_modelled_refusal(
                    &harness,
                    &case,
                    &body,
                    (409, "ConflictException", &status_conflict(&id, status)),
                )
                .await;
            }
        }

        // No refused recall may change the record: every row above was refused, so the
        // record is still exactly the one the rows were aimed at.
        let after = read(&harness, &seed_case, CATALOG, &id).await;
        assert_eq!(
            after, before,
            "case {seed_case:?}: a refused recall must change nothing, got {after:?}"
        );

        // The other side of the status gate, with a well-formed body: a recallable record
        // is recalled and every other one is refused about its status — so the rows above
        // differ from this one only in the content they carry.
        let case = format!("{status}, a well-formed recall");
        let body = recall_body(
            CATALOG,
            &id,
            "the partner found an error in the submitted figures",
            Some(&format!("tok-own-bound-well-formed-{index}")),
        );
        if RECALLABLE_STATUSES.contains(status) {
            harness.ok(&case, "RecallBenefitApplication", &body).await;
            let recalled = read(&harness, &case, CATALOG, &id).await;
            assert_eq!(
                recalled["Status"],
                json!(STATUS_PENDING_SUBMISSION),
                "case {case:?}: a recallable record must be recalled, got {recalled:?}"
            );
        } else {
            assert_modelled_refusal(
                &harness,
                &case,
                &body,
                (409, "ConflictException", &status_conflict(&id, status)),
            )
            .await;
            let still = read(&harness, &seed_case, CATALOG, &id).await;
            assert_eq!(
                still, before,
                "case {seed_case:?}: no refused recall may change the record, got {still:?}"
            );
        }
    }
}

