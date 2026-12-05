// SPDX-License-Identifier: CC0-1.0

//! Where the catalog resolution sits relative to the partner-entitlement denial, and where
//! the bounds this service invents for itself sit relative to both — over the wire.
//!
//! The rule under test: an operation that WRITES resolves the `Catalog` its request names
//! before the account-level entitlement gate, so a catalog this service does not hold is
//! answered with that lookup's own 404 `ResourceNotFoundException` (``Catalog `<name>` not
//! found``) whatever the calling account holds, and the gate refuses only a request whose
//! catalog resolved; a REPORTING operation keeps the gate ahead of its lookups, so an
//! un-entitled caller reading the service learns nothing about which catalogs exist.
//!
//! The second rule, from the same family: a bound this service puts on a member the model
//! constrains NOT AT ALL is the emulator's own and no refusal the modelled service has, so
//! it is answered only after every refusal the modelled service owns for that request —
//! the modelled constraints (the centralized walk) first, then the catalog lookup and the
//! entitlement gate above. A request that breaks such a bound AND names a catalog the
//! service does not hold, or comes from an un-entitled account, is therefore answered with
//! the 404 or the denial, and gets this service's own `ValidationException` only once both
//! of those passed. On a write aimed at a record the service already holds, the same reason
//! puts such a bound below the refusals that record's own state owns as well: the
//! application's STATUS and its `Revision` each answer the modelled `ConflictException`, so
//! a request aimed at a record that admits no content change is answered about that record
//! whatever content it carries, and one logical request gets ONE answer on either write
//! path. On the CREATE, which holds no record yet, the refusals that outrank such a bound
//! the same way are the ones its own request state owns: the `ClientToken` another create
//! already spent (the modelled `ConflictException`), the benefit lookup's 404
//! `ResourceNotFoundException`, and the `BenefitStatus` of a benefit the catalog no longer
//! offers.
//!
//! The tables span the class the rule covers rather than one call: every operation that
//! binds a `Catalog` member, split into the writing and the reporting side (and the split
//! is asserted to cover every one of them, so a new catalog-bound operation cannot escape
//! the table), crossed with several catalog names the modelled `CatalogName` pattern
//! admits (`^[A-Za-z0-9_-]+$`, `smithy_query(query="shape",shape="CatalogName")`) and no
//! catalog answers to, with both entitlements, and — on the other side — every catalog the
//! service holds. The one bad-catalog create the issue reported is one row among them.
//!
//! The second rule's rows span the same way: every write operation that owns a bound on an
//! unconstrained member (the create and the update, which carry such members directly, and
//! the amendment, which writes them through a `FieldPath`), crossed with each member the
//! bound applies to and each of the two request-level gates, and crossed back against the
//! SAME bodies once both gates pass — where the bound is what answers them. The gates on
//! the stored record are spanned the same way, on EACH write path that aims at one: the
//! application lookup (both identifier forms the modelled pattern admits, neither naming a
//! stored record), every modelled `BenefitApplicationStatus` the path is refused from, and
//! several forms of a `Revision` that is not the current one, crossed with each bounded
//! member — against the same bodies that the bound itself answers once the record is one
//! the path admits at its current revision.
//!
//! Every assertion goes over the wire through the shared
//! [`crate::benefit_application_lifecycle::Harness`] (`MultiServiceRouter::dispatch`,
//! `awsJson1_0`, `POST /`, `X-Amz-Target: PartnerCentralBenefitsService.<Operation>`).

use serde_json::{json, Value};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::ops::types::BENEFIT_APPLICATION_STATUS_VALUES;
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::state::{
    benefit_arn, APPLICATION_RESOURCE, IDEMPOTENT_PARAMETER_MISMATCH,
    MAX_AMENDMENTS_PER_REQUEST, MAX_ASSOCIATED_RESOURCE_ARN_LEN, MAX_DETAILS_MEMBERS,
    MAX_DETAILS_VALUE_LEN, MAX_FIELD_PATH_LEN, MIN_AMENDMENTS_PER_REQUEST, SEEDED_CATALOGS,
    STATUS_PENDING_SUBMISSION, TERMINAL_STATUSES, UPDATABLE_STATUSES, VALIDATION_REASON_BUSINESS,
    VALIDATION_REASON_FIELD,
};

use crate::amend_benefit_application::{amend_body, amendment};
use crate::application_status_gates::reach;
use crate::benefit_application_lifecycle::{error_code, text, Harness, CATALOG, REGION};
use crate::catalog_resolution_one_accessor::store_snapshot;
use crate::details_document_guard::flat_object;
use crate::member_refusal_one_construction::withdrawn_benefit;
use crate::reserved_tag_keys::element_requirement;
use crate::resource_tagging::expected_arn;
use crate::service_error_rules::{
    assert_validation_invariants, clause, message_of, one, pattern_clause,
    APPLICATION_IDENTIFIER_PATTERN, BENEFIT_IDENTIFIER_PATTERN, UNKNOWN_APPLICATION,
    UNKNOWN_BENEFIT,
};
use crate::unknown_catalog_lookup::{
    assert_catalog_not_found, catalog_bound_requests, unknown_catalogs, with_catalog,
};

/// The status this service serves its `AccessDeniedException` with, written out here
/// rather than read from the service's own constant so the value itself is under test. The
/// shape's modelled `@httpError` is 403 and the override is recorded behaviour, pinned on
/// its own in `tests/all/entitlement_denial.rs`.
const DENIED_STATUS: u16 = 400;

/// The sentence the entitlement gate refuses with, written out here rather than read from
/// the service's own constant so the text itself is under test. It carries no variable
/// part.
const ENTITLEMENT_MESSAGE: &str = "This action requires an active AWS partner benefit. \
Register as an AWS partner if you haven't already, or contact AWS partner central \
support.";

/// The catalog-bound operations that WRITE: each one mints, updates or retires a record
/// inside the catalog its request names (`smithy_query(query="digest")` for the surface,
/// and each operation's own documented effect for which side it is on).
const WRITING_OPERATIONS: &[&str] = &[
    "AmendBenefitApplication",
    "AssociateBenefitApplicationResource",
    "CancelBenefitApplication",
    "CreateBenefitApplication",
    "DisassociateBenefitApplicationResource",
    "RecallBenefitApplication",
    "SubmitBenefitApplication",
    "UpdateBenefitApplication",
];

/// The catalog-bound operations that only REPORT: a get or a listing of records the
/// catalog holds, which change nothing.
const REPORTING_OPERATIONS: &[&str] = &[
    "GetBenefit",
    "GetBenefitAllocation",
    "GetBenefitApplication",
    "ListBenefitAllocations",
    "ListBenefitApplications",
    "ListBenefits",
];

/// One well-formed request per catalog-bound operation, as the table drives it.
type Requests = Vec<(&'static str, Value)>;

/// The well-formed request per catalog-bound operation, split along the rule: the writing
/// side first, the reporting side second.
///
/// The split is checked against the whole set the sibling suite keeps, so an operation
/// that binds a `Catalog` and is named on neither list fails here instead of going
/// untested.
fn requests_by_side() -> (Requests, Requests) {
    let requests = catalog_bound_requests();
    let mut writing: Requests = Vec::new();
    let mut reporting: Requests = Vec::new();
    for (operation, body) in requests {
        if WRITING_OPERATIONS.contains(&operation) {
            writing.push((operation, body));
        } else if REPORTING_OPERATIONS.contains(&operation) {
            reporting.push((operation, body));
        } else {
            panic!(
                "case {operation:?}: a catalog-bound operation must be named on the writing or \
                 the reporting side of this suite"
            );
        }
    }
    let mut covered: Vec<&str> = writing
        .iter()
        .chain(reporting.iter())
        .map(|(operation, _)| *operation)
        .collect();
    covered.sort_unstable();
    let mut expected: Vec<&str> = WRITING_OPERATIONS
        .iter()
        .chain(REPORTING_OPERATIONS.iter())
        .copied()
        .collect();
    expected.sort_unstable();
    assert_eq!(
        covered, expected,
        "the two sides together must span every catalog-bound operation, got {covered:?}"
    );
    (writing, reporting)
}

/// Require the entitlement gate's own answer: [`DENIED_STATUS`], `AccessDeniedException`
/// and the fixed entitlement sentence.
async fn assert_denied(harness: &Harness, case: &str, operation: &str, body: &Value) {
    let (status, response) = harness.call(operation, body).await;
    assert_eq!(
        status, DENIED_STATUS,
        "case {case:?} on {operation}: expected {DENIED_STATUS}, got {status} with {response:?}"
    );
    assert_eq!(
        error_code(&response),
        "AccessDeniedException",
        "case {case:?} on {operation}: expected AccessDeniedException, got {response:?}"
    );
    let message = message_of(&response).unwrap_or_default();
    assert_eq!(
        message, ENTITLEMENT_MESSAGE,
        "case {case:?} on {operation}: expected the entitlement sentence, got {message:?}"
    );
}

/// The rule's own table: on every WRITING operation, a catalog this service does not hold
/// is answered with the catalog lookup's 404 — the same answer, down to the message, for a
/// caller the entitlement gate would deny and for one it would admit, because the catalog
/// is resolved before the gate is consulted.
#[tokio::test]
async fn a_writing_operation_answers_an_unheld_catalog_ahead_of_the_entitlement_gate() {
    let unentitled = Harness::unentitled();
    let entitled = Harness::new();
    let (writing, _) = requests_by_side();
    for (name, catalog) in unknown_catalogs() {
        assert!(
            !SEEDED_CATALOGS.contains(&catalog.as_str()),
            "case {name:?}: {catalog:?} must name no catalog this service holds"
        );
        for (operation, body) in &writing {
            let body = with_catalog(body, &catalog);
            // Both entitlements, pinned against the same expected answer, so the refusal
            // is the resource lookup's and not the account's.
            let case = format!("{name}, un-entitled");
            assert_catalog_not_found(&unentitled, &case, operation, &body).await;
            let case = format!("{name}, entitled");
            assert_catalog_not_found(&entitled, &case, operation, &body).await;
        }
    }
}

/// The other side of the gate's order: once the catalog resolves, a writing request from
/// an account with no active AWS partner benefit is still refused by the gate — on every
/// catalog this service holds, so the fix moved the catalog refusal ahead of the denial
/// without weakening it.
#[tokio::test]
async fn the_gate_still_refuses_a_writing_request_naming_a_catalog_this_service_holds() {
    let harness = Harness::unentitled();
    let (writing, _) = requests_by_side();
    for catalog in SEEDED_CATALOGS {
        for (operation, body) in &writing {
            let body = with_catalog(body, catalog);
            assert_denied(&harness, catalog, operation, &body).await;
        }
    }
}

/// The reporting side keeps the order it had: the denial answers an un-entitled caller
/// ahead of the catalog lookup, so the answer says nothing about which catalogs exist —
/// while the SAME request from an entitled caller reaches the lookup and gets its 404, so
/// the denial was a decision about the ACCOUNT and not a constant.
#[tokio::test]
async fn a_reporting_operation_answers_the_entitlement_denial_ahead_of_its_catalog_lookup() {
    let unentitled = Harness::unentitled();
    let entitled = Harness::new();
    let (_, reporting) = requests_by_side();
    for (name, catalog) in unknown_catalogs() {
        for (operation, body) in &reporting {
            let body = with_catalog(body, &catalog);
            assert_denied(&unentitled, name, operation, &body).await;
            let case = format!("{name}, entitled");
            assert_catalog_not_found(&entitled, &case, operation, &body).await;
        }
    }
}

/// Both refusals are reads of state: a request refused for an unheld catalog, and one
/// refused by the gate, leave every record this store holds exactly as it was — so the
/// reordering above moved no write ahead of either refusal.
#[tokio::test]
async fn a_refused_request_changes_nothing_whichever_refusal_answered_it() {
    let harness = Harness::unentitled();
    let before = store_snapshot(&harness);
    let (writing, reporting) = requests_by_side();
    for (name, catalog) in unknown_catalogs() {
        for (operation, body) in writing.iter().chain(reporting.iter()) {
            let body = with_catalog(body, &catalog);
            let (status, response) = harness.call(operation, &body).await;
            assert!(
                [404, DENIED_STATUS].contains(&status),
                "case {name:?} on {operation}: expected one of the two refusals, got {status} \
                 with {response:?}"
            );
        }
    }
    for catalog in SEEDED_CATALOGS {
        for (operation, body) in writing.iter().chain(reporting.iter()) {
            let body = with_catalog(body, catalog);
            assert_denied(&harness, catalog, operation, &body).await;
        }
    }
    let after = store_snapshot(&harness);
    assert_eq!(
        after, before,
        "a refused request must change no stored record"
    );
}

// ---------------------------------------------------------------------------
// The second rule: a bound this service owns answers after the state gates
// ---------------------------------------------------------------------------

/// The write operations whose rows this table carries, each enforcing a bound of this
/// service's OWN on a member the model constrains not at all: the create and the update,
/// which carry `PartnerContacts`, `FileDetails` and the unconstrained
/// `BenefitApplicationDetails` document directly, and the amendment, which writes those
/// same members through a `FieldPath` and bounds how
/// many amendments one request carries (`smithy_query(query="operation",
/// operation="CreateBenefitApplication,UpdateBenefitApplication,AmendBenefitApplication")`
/// shows the model puts no constraint on `Contact$Phone`, `FileInput$BusinessUseCase`,
/// `Document` or `AmendmentList`). `RecallBenefitApplication` owns two bounds of the same
/// kind — the model types its `Reason` and `ClientToken` as bare `String`s — and the same
/// rule is pinned for it in `tests/all/recall_benefit_application.rs`, over the statuses a
/// recall admits, because the draft at its current revision these rows are aimed at is not
/// one of them. Every other writing operation carries no such member.
const OPERATIONS_WITH_A_BOUND_OF_THEIR_OWN: &[&str] = &[
    "AmendBenefitApplication",
    "CreateBenefitApplication",
    "UpdateBenefitApplication",
];

/// The requirement a value past a length this service owns fails, written out here rather
/// than read from the service's own helper so the sentence itself is under test — the one
/// length requirement this service states (`tests/all/handler_enforced_length_wording.rs`).
fn max_length(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The requirement a details document holding more members than this service stores fails
/// (`tests/all/details_document_guard.rs`).
fn too_many_members() -> String {
    format!("Member must hold no more than {MAX_DETAILS_MEMBERS} members")
}

/// One request that breaks a bound this service OWNS and nothing the model constrains.
struct OwnBound {
    case: String,
    operation: &'static str,
    /// The body, naming [`CATALOG`]; the gate tables below replace that member.
    body: Value,
    /// The member path the refusal names once both state gates have passed.
    member: &'static str,
    /// The requirement that refusal states.
    requirement: String,
}

/// One request per (operation, unconstrained member) pair, each breaking that member's
/// bound by exactly one unit and satisfying every modelled constraint — the class the
/// second rule covers.
///
/// `identifier` and `revision` name the record the update and the amendment aim at, and
/// `benefit_identifier` the benefit the create applies for: a table driving a refusal the
/// state gates answer passes identifiers nothing resolves, while the table that drives the
/// bound itself passes a stored draft.
fn requests_breaking_a_bound_this_service_owns(
    benefit_identifier: &str,
    identifier: &str,
    revision: &str,
) -> Vec<OwnBound> {
    let over_long = "v".repeat(MAX_DETAILS_VALUE_LEN + 1);
    let contacts = json!([{ "Email": "ada@example.com", "Phone": over_long }]);
    let files = json!([{
        "FileURI": "s3://partner-bucket/plan.pdf",
        "BusinessUseCase": over_long,
    }]);
    let details = flat_object(MAX_DETAILS_MEMBERS + 1);
    let amendments = Value::Array(
        (0..=MAX_AMENDMENTS_PER_REQUEST)
            .map(|index| amendment(&format!("BenefitApplicationDetails.f{index}"), "x"))
            .collect(),
    );
    let phone = "partnerContacts.1.member.phone";
    let use_case = "fileDetails.1.member.businessUseCase";
    let value_bound = max_length(MAX_DETAILS_VALUE_LEN);

    let create = |token: &str, member: &str, value: &Value| {
        let mut body = json!({
            "Catalog": CATALOG,
            "ClientToken": token,
            "BenefitIdentifier": benefit_identifier,
            "Name": "own-bound-order",
        });
        body[member] = value.clone();
        body
    };
    let update = |token: &str, member: &str, value: &Value| {
        let mut body = json!({
            "Catalog": CATALOG,
            "ClientToken": token,
            "Identifier": identifier,
            "Revision": revision,
        });
        body[member] = value.clone();
        body
    };

    let rows = vec![
        OwnBound {
            case: "a create whose contact Phone is one character past the bound".to_string(),
            operation: "CreateBenefitApplication",
            body: create("own-bound-create-phone", "PartnerContacts", &contacts),
            member: phone,
            requirement: value_bound.clone(),
        },
        OwnBound {
            case: "a create whose attachment BusinessUseCase is one character past the bound"
                .to_string(),
            operation: "CreateBenefitApplication",
            body: create("own-bound-create-use-case", "FileDetails", &files),
            member: use_case,
            requirement: value_bound.clone(),
        },
        OwnBound {
            case: "a create whose details document holds one member too many".to_string(),
            operation: "CreateBenefitApplication",
            body: create(
                "own-bound-create-details",
                "BenefitApplicationDetails",
                &details,
            ),
            member: "benefitApplicationDetails",
            requirement: too_many_members(),
        },
        OwnBound {
            case: "an update whose contact Phone is one character past the bound".to_string(),
            operation: "UpdateBenefitApplication",
            body: update("own-bound-update-phone", "PartnerContacts", &contacts),
            member: phone,
            requirement: value_bound.clone(),
        },
        OwnBound {
            case: "an update whose attachment BusinessUseCase is one character past the bound"
                .to_string(),
            operation: "UpdateBenefitApplication",
            body: update("own-bound-update-use-case", "FileDetails", &files),
            member: use_case,
            requirement: value_bound.clone(),
        },
        OwnBound {
            case: "an update whose details document holds one member too many".to_string(),
            operation: "UpdateBenefitApplication",
            body: update(
                "own-bound-update-details",
                "BenefitApplicationDetails",
                &details,
            ),
            member: "benefitApplicationDetails",
            requirement: too_many_members(),
        },
        OwnBound {
            case: "an amendment carrying one amendment too many".to_string(),
            operation: "AmendBenefitApplication",
            body: amend_body(identifier, revision, "own-bound-amend-count", amendments),
            member: "amendments",
            requirement: max_length(MAX_AMENDMENTS_PER_REQUEST),
        },
        OwnBound {
            case: "an amendment writing a Phone one character past the bound".to_string(),
            operation: "AmendBenefitApplication",
            body: amend_body(
                identifier,
                revision,
                "own-bound-amend-phone",
                json!([amendment("PartnerContacts[0].Phone", &over_long)]),
            ),
            member: "amendments.1.member.newValue",
            requirement: value_bound,
        },
    ];

    // The table must span every write that owns such a bound, so one that grew a member of
    // this kind cannot escape the rule, and each of them is on the writing side above.
    let mut covered: Vec<&str> = rows.iter().map(|row| row.operation).collect();
    covered.sort_unstable();
    covered.dedup();
    assert_eq!(
        covered, OPERATIONS_WITH_A_BOUND_OF_THEIR_OWN,
        "the table must span every write that bounds an unconstrained member, got {covered:?}"
    );
    for operation in covered {
        assert!(
            WRITING_OPERATIONS.contains(&operation),
            "case {operation:?}: a request that writes must be on the writing side"
        );
    }
    rows
}

/// One request that breaks a MODELLED constraint as well as a bound this service owns: the
/// walk's refusal is what such a request is answered with, wherever the gates would have
/// refused it.
struct ModelledFirst {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// The message the centralized walk's refusal carries, naming the modelled member.
    expected: String,
}

/// One such request per write that owns a bound: the identifier member carries a value
/// outside its modelled `@pattern`, and the same body also breaks this service's own bound.
fn requests_breaking_a_modelled_constraint_too() -> Vec<ModelledFirst> {
    let over_long = "v".repeat(MAX_DETAILS_VALUE_LEN + 1);
    let contacts = json!([{ "Email": "ada@example.com", "Phone": over_long }]);
    let amendments = Value::Array(
        (0..=MAX_AMENDMENTS_PER_REQUEST)
            .map(|index| amendment(&format!("BenefitApplicationDetails.f{index}"), "x"))
            .collect(),
    );
    vec![
        ModelledFirst {
            case: "a create naming a benefit outside the modelled pattern",
            operation: "CreateBenefitApplication",
            body: json!({
                "Catalog": CATALOG,
                "ClientToken": "modelled-first-create",
                "BenefitIdentifier": "not-a-benefit-identifier",
                "Name": "own-bound-order",
                "PartnerContacts": contacts,
            }),
            expected: one(&pattern_clause(
                "benefitIdentifier",
                BENEFIT_IDENTIFIER_PATTERN,
            )),
        },
        ModelledFirst {
            case: "an update naming an application outside the modelled pattern",
            operation: "UpdateBenefitApplication",
            body: json!({
                "Catalog": CATALOG,
                "ClientToken": "modelled-first-update",
                "Identifier": "not-an-application-identifier",
                "Revision": "1",
                "PartnerContacts": contacts,
            }),
            expected: one(&pattern_clause(
                "identifier",
                APPLICATION_IDENTIFIER_PATTERN,
            )),
        },
        ModelledFirst {
            case: "an amendment naming an application outside the modelled pattern",
            operation: "AmendBenefitApplication",
            body: amend_body(
                "not-an-application-identifier",
                "1",
                "modelled-first-amend",
                amendments,
            ),
            expected: one(&pattern_clause(
                "identifier",
                APPLICATION_IDENTIFIER_PATTERN,
            )),
        },
    ]
}

/// Require this service's own refusal: 400 `ValidationException` whose message is the
/// envelope over the clause naming `member` and `requirement`, with the field-validation
/// reason.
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

/// A catalog this service does not hold outranks every bound this service owns: the answer
/// is the catalog lookup's 404, identical for a caller the gate would deny and one it would
/// admit, on every write that owns such a bound and for every member it bounds.
#[tokio::test]
async fn an_unheld_catalog_outranks_a_bound_this_service_owns() {
    let unentitled = Harness::unentitled();
    let entitled = Harness::new();
    // No record answers to either identifier, which is what makes the rows below a
    // question about the ORDER and not about what the store holds.
    let rows =
        || requests_breaking_a_bound_this_service_owns(UNKNOWN_BENEFIT, UNKNOWN_APPLICATION, "1");
    for (name, catalog) in unknown_catalogs() {
        assert!(
            !SEEDED_CATALOGS.contains(&catalog.as_str()),
            "case {name:?}: {catalog:?} must name no catalog this service holds"
        );
        for row in rows() {
            let body = with_catalog(&row.body, &catalog);
            let case = format!("{name}, {}, un-entitled", row.case);
            assert_catalog_not_found(&unentitled, &case, row.operation, &body).await;
            let case = format!("{name}, {}, entitled", row.case);
            assert_catalog_not_found(&entitled, &case, row.operation, &body).await;
        }
    }
}

/// The entitlement gate outranks them too: with the catalog resolved, a request from an
/// account holding no active AWS partner benefit is denied rather than told about a bound
/// this service invented — on every catalog the service holds.
#[tokio::test]
async fn the_entitlement_gate_outranks_a_bound_this_service_owns() {
    let harness = Harness::unentitled();
    let rows =
        || requests_breaking_a_bound_this_service_owns(UNKNOWN_BENEFIT, UNKNOWN_APPLICATION, "1");
    for catalog in SEEDED_CATALOGS {
        for row in rows() {
            let body = with_catalog(&row.body, catalog);
            let case = format!("{catalog}, {}", row.case);
            assert_denied(&harness, &case, row.operation, &body).await;
        }
    }
}

/// The other side of that order, so the two tables above pin a decision and not a constant:
/// the SAME bodies, with a catalog the service holds and an entitled caller, are answered
/// by the bound itself — 400 `ValidationException` naming the member and the requirement —
/// and change no stored record.
#[tokio::test]
async fn a_bound_this_service_owns_answers_once_both_state_gates_have_passed() {
    let harness = Harness::new();
    let benefit_identifier = text("seed", &harness.active_benefit().await, "Id");
    let created = harness
        .create(
            "seed",
            &json!({
                "Catalog": CATALOG,
                "ClientToken": "own-bound-order-seed",
                "BenefitIdentifier": benefit_identifier,
                "Name": "own-bound-order",
                // Bounded values in both list members, so the amendment row below has an
                // element to write and moves nothing but the value under test.
                "PartnerContacts": [{ "Email": "ada@example.com", "Phone": "+1-555-0100" }],
                "FileDetails": [{
                    "FileURI": "s3://partner-bucket/plan.pdf",
                    "BusinessUseCase": "funding request",
                }],
            }),
        )
        .await;
    let identifier = text("seed", &created, "Id");
    let revision = text("seed", &created, "Revision");

    let before = harness.get("seed", &identifier).await;
    let snapshot = store_snapshot(&harness);
    for row in
        requests_breaking_a_bound_this_service_owns(&benefit_identifier, &identifier, &revision)
    {
        let (status, out) = harness.call(row.operation, &row.body).await;
        assert_own_bound_refused(&row.case, status, &out, row.member, &row.requirement);
    }
    let after = harness.get("after", &identifier).await;
    assert_eq!(
        after, before,
        "a request refused by a bound this service owns must change nothing, got {after:?}"
    );
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a request refused by a bound this service owns must change no stored record"
    );
}

/// Above both gates sits the walk over the MODELLED constraints: a request that breaks one
/// of those as well as a bound this service owns is answered with the walk's refusal,
/// naming the modelled member — whether the catalog it names is one the service holds and
/// whatever the calling account holds.
#[tokio::test]
async fn a_modelled_constraint_outranks_the_state_gates_and_this_services_own_bounds() {
    let unentitled = Harness::unentitled();
    let entitled = Harness::new();
    for row in requests_breaking_a_modelled_constraint_too() {
        // (case, the harness, the catalog the request names)
        let probes: [(String, &Harness, String); 3] = [
            (
                format!("{}, a catalog the service holds, entitled", row.case),
                &entitled,
                CATALOG.to_string(),
            ),
            (
                format!("{}, a catalog the service holds, un-entitled", row.case),
                &unentitled,
                CATALOG.to_string(),
            ),
            (
                format!("{}, a catalog the service does not hold, un-entitled", row.case),
                &unentitled,
                "not-a-real-catalog-34556872".to_string(),
            ),
        ];
        for (case, harness, catalog) in probes {
            let body = with_catalog(&row.body, &catalog);
            let (status, out) = harness.call(row.operation, &body).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the walk's 400, got {status} with {out:?}"
            );
            assert_eq!(
                error_code(&out),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {out:?}"
            );
            let message = message_of(&out).unwrap_or_else(|| {
                panic!("case {case:?}: the refusal carries no Message: {out:?}")
            });
            assert_validation_invariants(&case, &message);
            assert_eq!(
                message, row.expected,
                "case {case:?}: expected {:?}, got {message:?}",
                row.expected
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The same rule, against the gates on the STORED RECORD: its status and its revision
// ---------------------------------------------------------------------------

/// The sentence a refusal that the application's STATUS owns carries, written out here
/// rather than read from the service's own helper so the text itself is under test; the
/// variable parts are the record under test, the status it is in, and the change that
/// status does not allow.
fn status_conflict(id: &str, status: &str, action: &str) -> String {
    format!("benefit application {id} is {status}, so it cannot be {action}")
}

/// The sentence an optimistic-concurrency refusal carries, written out here for the same
/// reason: the stored revision first, the revision the request named second.
fn revision_conflict(id: &str, current: &str, requested: &str) -> String {
    format!("benefit application {id} is at revision {current}, not {requested}")
}

/// Require the modelled `ConflictException` the record's own state answers with: HTTP 409,
/// the code, and the exact sentence.
async fn assert_state_gate_refused(
    harness: &Harness,
    case: &str,
    operation: &str,
    body: &Value,
    expected: &str,
) {
    let (status, out) = harness.call(operation, body).await;
    assert_eq!(
        status, 409,
        "case {case:?} on {operation}: expected the 409 the record's state owns, got {status} \
         with {out:?}"
    );
    assert_eq!(
        error_code(&out),
        "ConflictException",
        "case {case:?} on {operation}: expected ConflictException, got {out:?}"
    );
    let message = message_of(&out)
        .unwrap_or_else(|| panic!("case {case:?} on {operation}: no Message: {out:?}"));
    assert_eq!(
        message, expected,
        "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
    );
}

/// One stored application of [`CATALOG`] carrying a bounded value in both list members, so
/// a row aimed at it differs from its neighbours only in the value under test and in the
/// state the record is in, and the amendment path has an element to write.
async fn seed_bounded_application(harness: &Harness, case: &str, token: &str) -> String {
    let benefit_identifier = text(case, &harness.active_benefit().await, "Id");
    let created = harness
        .create(
            case,
            &json!({
                "Catalog": CATALOG,
                "ClientToken": token,
                "BenefitIdentifier": benefit_identifier,
                "Name": "state-before-content",
                "PartnerContacts": [{ "Email": "ada@example.com", "Phone": "+1-555-0100" }],
                "FileDetails": [{
                    "FileURI": "s3://partner-bucket/plan.pdf",
                    "BusinessUseCase": "funding request",
                }],
            }),
        )
        .await;
    text(case, &created, "Id")
}

/// The rows of the bound table that the UPDATE path carries, aimed at one stored record.
fn update_rows(identifier: &str, revision: &str) -> Vec<OwnBound> {
    requests_breaking_a_bound_this_service_owns(UNKNOWN_BENEFIT, identifier, revision)
        .into_iter()
        .filter(|row| row.operation == "UpdateBenefitApplication")
        .collect()
}

/// The same body as a different REQUEST, so no row is read as a retry of another.
fn with_client_token(body: &Value, token: &str) -> Value {
    let mut body = body.clone();
    body["ClientToken"] = json!(token);
    body
}

/// The application's STATUS outranks every bound this service owns: an update aimed at a
/// record that admits no content change is answered with that record's 409
/// `ConflictException` even when the content it carries breaks a bound, and nothing is
/// persisted.
///
/// The rows are every modelled `BenefitApplicationStatus`
/// (`BENEFIT_APPLICATION_STATUS_VALUES`, so the set cannot drift from the model) crossed
/// with each member this service bounds — and the draft rows are the other side of the
/// order, where the gate passes and the bound itself is what answers, so the table pins a
/// decision rather than a constant.
#[tokio::test]
async fn the_status_gate_outranks_a_bound_this_service_owns() {
    let harness = Harness::new();
    for (index, status) in BENEFIT_APPLICATION_STATUS_VALUES.iter().enumerate() {
        let seed_case = format!("an application in {status}");
        let identifier =
            seed_bounded_application(&harness, &seed_case, &format!("status-gate-seed-{index}"))
                .await;
        reach(&harness, &seed_case, CATALOG, &identifier, status).await;

        let before = harness.get(&seed_case, &identifier).await;
        // The CURRENT revision, so a refusal below is the status's and not the revision
        // check's.
        let revision = text(&seed_case, &before, "Revision");
        let snapshot = store_snapshot(&harness);
        for (row_index, row) in update_rows(&identifier, &revision).into_iter().enumerate() {
            let case = format!("{status}, {}", row.case);
            let body = with_client_token(&row.body, &format!("status-gate-{index}-{row_index}"));
            if UPDATABLE_STATUSES.contains(status) {
                let (http, out) = harness.call(row.operation, &body).await;
                assert_own_bound_refused(&case, http, &out, row.member, &row.requirement);
            } else {
                assert_state_gate_refused(
                    &harness,
                    &case,
                    row.operation,
                    &body,
                    &status_conflict(&identifier, status, "updated"),
                )
                .await;
            }
        }
        let after = harness.get(&seed_case, &identifier).await;
        assert_eq!(
            after, before,
            "case {seed_case:?}: a refused update must change nothing, got {after:?}"
        );
        assert_eq!(
            store_snapshot(&harness),
            snapshot,
            "case {seed_case:?}: a refused update must change no stored record"
        );
    }
}

/// Optimistic concurrency outranks them too: an update built on a revision that is not the
/// record's current one is answered with the revision's 409 `ConflictException` even when
/// the content it carries breaks a bound — while the SAME bodies carrying the current
/// revision are answered by the bound itself.
///
/// The rows differ along the form the stale revision takes (one behind, one ahead, and a
/// value that is not a number at all) crossed with each bounded member, on a draft whose
/// status gate passes, so the only gate left is the revision's.
#[tokio::test]
async fn the_revision_gate_outranks_a_bound_this_service_owns() {
    let harness = Harness::new();
    let identifier =
        seed_bounded_application(&harness, "a draft at its current revision", "revision-gate-seed")
            .await;
    let before = harness.get("a draft at its current revision", &identifier).await;
    assert_eq!(
        before["Status"],
        json!(STATUS_PENDING_SUBMISSION),
        "the subject must be a draft, so the status gate passes: got {before:?}"
    );
    let current = text("a draft at its current revision", &before, "Revision");
    let number: u64 = current
        .parse()
        .unwrap_or_else(|error| panic!("the stored revision {current:?} is a number: {error}"));
    let snapshot = store_snapshot(&harness);

    let stale: [(&str, String); 3] = [
        ("one revision behind", (number - 1).to_string()),
        ("one revision ahead", (number + 1).to_string()),
        ("a revision that is not a number", "not-a-revision".to_string()),
    ];
    for (index, (revision_case, named)) in stale.iter().enumerate() {
        for (row_index, row) in update_rows(&identifier, named).into_iter().enumerate() {
            let case = format!("{revision_case}, {}", row.case);
            let body = with_client_token(&row.body, &format!("revision-gate-{index}-{row_index}"));
            assert_state_gate_refused(
                &harness,
                &case,
                row.operation,
                &body,
                &revision_conflict(&identifier, &current, named),
            )
            .await;
        }
    }

    // The other side of that order: the same bodies at the current revision are answered
    // by the bound this service owns.
    for (row_index, row) in update_rows(&identifier, &current).into_iter().enumerate() {
        let case = format!("the current revision, {}", row.case);
        let body = with_client_token(&row.body, &format!("revision-gate-current-{row_index}"));
        let (http, out) = harness.call(row.operation, &body).await;
        assert_own_bound_refused(&case, http, &out, row.member, &row.requirement);
    }

    let after = harness.get("a draft at its current revision", &identifier).await;
    assert_eq!(
        after, before,
        "a refused update must change nothing, got {after:?}"
    );
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a refused update must change no stored record"
    );
}

/// One logical request gets ONE answer whichever write path it arrives on: the same
/// out-of-bound value for the same stored member of the same record is answered by that
/// record's state on both the update and the amendment path, and by the bound itself on
/// each path whose own state gate passes.
///
/// The rows are every modelled `BenefitApplicationStatus`, which is what makes the two
/// paths comparable: an update is admitted only by a draft and an amendment by any
/// non-terminal record, so each row states which gate each path is answering.
#[tokio::test]
async fn one_logical_request_gets_one_answer_on_either_write_path() {
    let harness = Harness::new();
    let over_long = "v".repeat(MAX_DETAILS_VALUE_LEN + 1);
    let value_bound = max_length(MAX_DETAILS_VALUE_LEN);
    for (index, status) in BENEFIT_APPLICATION_STATUS_VALUES.iter().enumerate() {
        let seed_case = format!("an application in {status}");
        let identifier =
            seed_bounded_application(&harness, &seed_case, &format!("one-answer-seed-{index}"))
                .await;
        reach(&harness, &seed_case, CATALOG, &identifier, status).await;
        let before = harness.get(&seed_case, &identifier).await;
        let revision = text(&seed_case, &before, "Revision");

        // The same stored member (`PartnerContacts[0].Phone`), the same out-of-bound
        // value, once as the list the update supplies and once as the value an amendment
        // writes.
        let update = json!({
            "Catalog": CATALOG,
            "ClientToken": format!("one-answer-update-{index}"),
            "Identifier": identifier,
            "Revision": revision,
            "PartnerContacts": [{ "Email": "ada@example.com", "Phone": over_long }],
        });
        let amend = amend_body(
            &identifier,
            &revision,
            &format!("one-answer-amend-{index}"),
            json!([amendment("PartnerContacts[0].Phone", &over_long)]),
        );

        let case = format!("{status}, the update path");
        if UPDATABLE_STATUSES.contains(status) {
            let (http, out) = harness.call("UpdateBenefitApplication", &update).await;
            assert_own_bound_refused(
                &case,
                http,
                &out,
                "partnerContacts.1.member.phone",
                &value_bound,
            );
        } else {
            assert_state_gate_refused(
                &harness,
                &case,
                "UpdateBenefitApplication",
                &update,
                &status_conflict(&identifier, status, "updated"),
            )
            .await;
        }

        let case = format!("{status}, the amendment path");
        if TERMINAL_STATUSES.contains(status) {
            assert_state_gate_refused(
                &harness,
                &case,
                "AmendBenefitApplication",
                &amend,
                &status_conflict(&identifier, status, "amended"),
            )
            .await;
        } else {
            let (http, out) = harness.call("AmendBenefitApplication", &amend).await;
            assert_own_bound_refused(
                &case,
                http,
                &out,
                "amendments.1.member.newValue",
                &value_bound,
            );
        }

        let after = harness.get(&seed_case, &identifier).await;
        assert_eq!(
            after, before,
            "case {seed_case:?}: neither refused write may change anything, got {after:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The same rule on the AMENDMENT path, and the lookup that fronts both paths
// ---------------------------------------------------------------------------

/// The requirement a count below a minimum this service owns fails: the other end of the
/// one length requirement this service states, written out here rather than read from the
/// service's own helper so the sentence itself is under test.
fn min_length(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The sentence a lookup that found no application refuses with, written out here for the
/// same reason; its variable part is the identifier the REQUEST named the record with.
fn application_not_found(identifier: &str) -> String {
    format!("BenefitApplication `{identifier}` not found")
}

/// A `FieldPath` one character past the length this service bounds a path to, so a row
/// carrying it breaks that bound and nothing the model states (`Amendment$FieldPath` is an
/// unconstrained `String`, `smithy_query(query="shape",shape="Amendment")`).
fn over_long_field_path() -> String {
    let prefix = "BenefitApplicationDetails.";
    format!(
        "{prefix}{}",
        "a".repeat(MAX_FIELD_PATH_LEN + 1 - prefix.chars().count())
    )
}

/// An amendment list of `count` amendments, each writing its own position of the details
/// document.
fn amendments_of_count(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| amendment(&format!("BenefitApplicationDetails.f{index}"), "x"))
            .collect(),
    )
}

/// The rows of the bound table that the AMENDMENT path carries, aimed at one record, plus
/// the rest of the class that path owns: the OTHER end of the amendment-count bound (the
/// model gives `AmendmentList` no `@length` at all, so both of its ends are this service's
/// own), a count far past the maximum rather than one past it, and the `FieldPath` length
/// bound this service puts on another member the model leaves unconstrained.
fn amend_rows(identifier: &str, revision: &str) -> Vec<OwnBound> {
    let mut rows: Vec<OwnBound> =
        requests_breaking_a_bound_this_service_owns(UNKNOWN_BENEFIT, identifier, revision)
            .into_iter()
            .filter(|row| row.operation == "AmendBenefitApplication")
            .collect();
    rows.push(OwnBound {
        case: "an amendment carrying no amendment at all".to_string(),
        operation: "AmendBenefitApplication",
        body: amend_body(identifier, revision, "own-bound-amend-none", json!([])),
        member: "amendments",
        requirement: min_length(MIN_AMENDMENTS_PER_REQUEST),
    });
    rows.push(OwnBound {
        case: "an amendment carrying several times the most a request may carry".to_string(),
        operation: "AmendBenefitApplication",
        body: amend_body(
            identifier,
            revision,
            "own-bound-amend-many",
            amendments_of_count(3 * MAX_AMENDMENTS_PER_REQUEST),
        ),
        member: "amendments",
        requirement: max_length(MAX_AMENDMENTS_PER_REQUEST),
    });
    rows.push(OwnBound {
        case: "an amendment whose FieldPath is one character past the bound".to_string(),
        operation: "AmendBenefitApplication",
        body: amend_body(
            identifier,
            revision,
            "own-bound-amend-path",
            json!([amendment(&over_long_field_path(), "x")]),
        ),
        member: "amendments.1.member.fieldPath",
        requirement: max_length(MAX_FIELD_PATH_LEN),
    });
    rows
}

/// Require the modelled `ResourceNotFoundException` the application lookup answers with:
/// HTTP 404, the code, and the exact sentence naming the identifier the request used.
async fn assert_application_not_found(
    harness: &Harness,
    case: &str,
    operation: &str,
    body: &Value,
    identifier: &str,
) {
    let (status, out) = harness.call(operation, body).await;
    assert_eq!(
        status, 404,
        "case {case:?} on {operation}: expected the lookup's 404, got {status} with {out:?}"
    );
    assert_eq!(
        error_code(&out),
        "ResourceNotFoundException",
        "case {case:?} on {operation}: expected ResourceNotFoundException, got {out:?}"
    );
    let message = message_of(&out)
        .unwrap_or_else(|| panic!("case {case:?} on {operation}: no Message: {out:?}"));
    let expected = application_not_found(identifier);
    assert_eq!(
        message, expected,
        "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
    );
}

/// The application lookup outranks every bound this service owns, on EITHER write path: a
/// request naming an identifier the modelled pattern admits and no record of the catalog
/// answers to is the lookup's own 404 `ResourceNotFoundException`, whatever content the
/// request carries.
///
/// The rows cross both identifier forms the modelled
/// `^(arn:.+|benappl-[0-9a-z]{14})$` admits with every bounded member of both write paths,
/// so the answer cannot depend on how the record was named or on which bound the body
/// breaks.
#[tokio::test]
async fn the_application_lookup_outranks_a_bound_this_service_owns() {
    let harness = Harness::new();
    let identifiers: [(&str, String); 2] = [
        ("an id no create minted", UNKNOWN_APPLICATION.to_string()),
        (
            "an ARN no create minted",
            expected_arn(CATALOG, APPLICATION_RESOURCE, UNKNOWN_APPLICATION),
        ),
    ];
    let snapshot = store_snapshot(&harness);
    for (index, (name, identifier)) in identifiers.iter().enumerate() {
        let rows = update_rows(identifier, "1")
            .into_iter()
            .chain(amend_rows(identifier, "1"));
        for (row_index, row) in rows.enumerate() {
            let case = format!("{name}, {}", row.case);
            let body = with_client_token(&row.body, &format!("lookup-gate-{index}-{row_index}"));
            assert_application_not_found(&harness, &case, row.operation, &body, identifier).await;
        }
    }
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a request refused by the application lookup must change no stored record"
    );
}

/// The application's STATUS outranks every bound this service owns on the amendment path
/// too: an amendment aimed at a record AWS has finished with is answered with that record's
/// 409 `ConflictException` even when the amendments it carries break a bound, and nothing is
/// persisted.
///
/// The rows are every modelled `BenefitApplicationStatus`
/// (`BENEFIT_APPLICATION_STATUS_VALUES`, so the set cannot drift from the model) crossed
/// with each member this service bounds on this path — and the non-terminal rows are the
/// other side of the order, where the gate passes and the bound itself is what answers.
#[tokio::test]
async fn the_status_gate_outranks_a_bound_this_service_owns_on_the_amendment_path() {
    let harness = Harness::new();
    for (index, status) in BENEFIT_APPLICATION_STATUS_VALUES.iter().enumerate() {
        let seed_case = format!("an application in {status}");
        let identifier = seed_bounded_application(
            &harness,
            &seed_case,
            &format!("amend-status-gate-seed-{index}"),
        )
        .await;
        reach(&harness, &seed_case, CATALOG, &identifier, status).await;

        let before = harness.get(&seed_case, &identifier).await;
        // The CURRENT revision, so a refusal below is the status's and not the revision
        // check's.
        let revision = text(&seed_case, &before, "Revision");
        let snapshot = store_snapshot(&harness);
        for (row_index, row) in amend_rows(&identifier, &revision).into_iter().enumerate() {
            let case = format!("{status}, {}", row.case);
            let body =
                with_client_token(&row.body, &format!("amend-status-gate-{index}-{row_index}"));
            if TERMINAL_STATUSES.contains(status) {
                assert_state_gate_refused(
                    &harness,
                    &case,
                    row.operation,
                    &body,
                    &status_conflict(&identifier, status, "amended"),
                )
                .await;
            } else {
                let (http, out) = harness.call(row.operation, &body).await;
                assert_own_bound_refused(&case, http, &out, row.member, &row.requirement);
            }
        }
        let after = harness.get(&seed_case, &identifier).await;
        assert_eq!(
            after, before,
            "case {seed_case:?}: a refused amendment must change nothing, got {after:?}"
        );
        assert_eq!(
            store_snapshot(&harness),
            snapshot,
            "case {seed_case:?}: a refused amendment must change no stored record"
        );
    }
}

/// Optimistic concurrency outranks them on the amendment path too: an amendment built on a
/// revision that is not the record's current one is answered with the revision's 409
/// `ConflictException` even when the amendments it carries break a bound — while the SAME
/// bodies carrying the current revision are answered by the bound itself.
///
/// The rows differ along the form the stale revision takes (one behind, one ahead, and a
/// value that is not a number at all) crossed with each bounded member of this path, on a
/// draft whose status gate passes, so the only gate left is the revision's.
#[tokio::test]
async fn the_revision_gate_outranks_a_bound_this_service_owns_on_the_amendment_path() {
    let harness = Harness::new();
    let identifier = seed_bounded_application(
        &harness,
        "a draft at its current revision",
        "amend-revision-gate-seed",
    )
    .await;
    let before = harness
        .get("a draft at its current revision", &identifier)
        .await;
    assert_eq!(
        before["Status"],
        json!(STATUS_PENDING_SUBMISSION),
        "the subject must be a draft, so the status gate passes: got {before:?}"
    );
    let current = text("a draft at its current revision", &before, "Revision");
    let number: u64 = current
        .parse()
        .unwrap_or_else(|error| panic!("the stored revision {current:?} is a number: {error}"));
    let snapshot = store_snapshot(&harness);

    let stale: [(&str, String); 3] = [
        ("one revision behind", (number - 1).to_string()),
        ("one revision ahead", (number + 1).to_string()),
        ("a revision that is not a number", "not-a-revision".to_string()),
    ];
    for (index, (revision_case, named)) in stale.iter().enumerate() {
        for (row_index, row) in amend_rows(&identifier, named).into_iter().enumerate() {
            let case = format!("{revision_case}, {}", row.case);
            let body = with_client_token(
                &row.body,
                &format!("amend-revision-gate-{index}-{row_index}"),
            );
            assert_state_gate_refused(
                &harness,
                &case,
                row.operation,
                &body,
                &revision_conflict(&identifier, &current, named),
            )
            .await;
        }
    }

    // The other side of that order: the same bodies at the current revision are answered
    // by the bound this service owns.
    for (row_index, row) in amend_rows(&identifier, &current).into_iter().enumerate() {
        let case = format!("the current revision, {}", row.case);
        let body = with_client_token(
            &row.body,
            &format!("amend-revision-gate-current-{row_index}"),
        );
        let (http, out) = harness.call(row.operation, &body).await;
        assert_own_bound_refused(&case, http, &out, row.member, &row.requirement);
    }

    let after = harness
        .get("a draft at its current revision", &identifier)
        .await;
    assert_eq!(
        after, before,
        "a refused amendment must change nothing, got {after:?}"
    );
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a refused amendment must change no stored record"
    );
}

// ---------------------------------------------------------------------------
// The same rule on the CREATE path, against the refusals the modelled service owns for a
// create: the benefit lookup's 404, the benefit's own status and the spent `ClientToken`
// ---------------------------------------------------------------------------

/// An `AssociatedResources` element one character past the length this service applies to a
/// resource ARN it would persist, written as an ARN so the row differs from its neighbours
/// only in that length.
fn over_long_arn() -> String {
    const PREFIX: &str = "arn:aws:s3:::";
    let arn = format!(
        "{PREFIX}{}",
        "a".repeat(MAX_ASSOCIATED_RESOURCE_ARN_LEN + 1 - PREFIX.chars().count())
    );
    assert_eq!(
        arn.chars().count(),
        MAX_ASSOCIATED_RESOURCE_ARN_LEN + 1,
        "case \"an over-long ARN\": the row must sit exactly one character past the bound"
    );
    arn
}

/// Every bound the CREATE owns, as the bodies that break one of them by a single unit and
/// satisfy every modelled constraint: the rows the table above carries for this operation,
/// plus the `AssociatedResources` ARN — whose elements the modelled `Arns` leaves
/// unconstrained while the member an association names one resource on carries the model's
/// own `length {max}` (`MAX_ASSOCIATED_RESOURCE_ARN_LEN`), so the create applies that
/// published bound to the list form of the same write.
///
/// `benefit_identifier` is the benefit the create applies for, so one table drives both
/// sides of the order: a benefit the catalog does not hold, one it no longer offers, and the
/// active benefit the bound itself answers for.
fn create_rows(benefit_identifier: &str) -> Vec<OwnBound> {
    let mut rows: Vec<OwnBound> =
        requests_breaking_a_bound_this_service_owns(benefit_identifier, UNKNOWN_APPLICATION, "1")
            .into_iter()
            .filter(|row| row.operation == "CreateBenefitApplication")
            .collect();
    rows.push(OwnBound {
        case: "a create whose associated resource ARN is one character past the bound".to_string(),
        operation: "CreateBenefitApplication",
        body: json!({
            "Catalog": CATALOG,
            "ClientToken": "own-bound-create-arn",
            "BenefitIdentifier": benefit_identifier,
            "Name": "own-bound-order",
            "AssociatedResources": [over_long_arn()],
        }),
        member: "associatedResources",
        requirement: element_requirement(&max_length(MAX_ASSOCIATED_RESOURCE_ARN_LEN)),
    });
    assert_eq!(
        rows.len(),
        4,
        "case \"the create table\": every member the create bounds must be a row, got {:?}",
        rows.iter().map(|row| row.case.clone()).collect::<Vec<_>>()
    );
    rows
}

/// The sentence the benefit lookup refuses with, written out here rather than read from the
/// service's own helper so the text itself is under test; the variable part is the
/// identifier the request named.
fn benefit_not_found(identifier: &str) -> String {
    format!("Benefit `{identifier}` not found")
}

/// Require the benefit lookup's own answer: 404 `ResourceNotFoundException` naming the
/// benefit the request asked for.
async fn assert_benefit_not_found(harness: &Harness, case: &str, body: &Value, identifier: &str) {
    let (status, out) = harness.call("CreateBenefitApplication", body).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the benefit lookup's 404, got {status} with {out:?}"
    );
    assert_eq!(
        error_code(&out),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {out:?}"
    );
    let message = message_of(&out)
        .unwrap_or_else(|| panic!("case {case:?}: the refusal carries no Message: {out:?}"));
    let expected = benefit_not_found(identifier);
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}

/// The benefit the create applies for outranks every bound this service owns: a create
/// naming a benefit the catalog does not hold is answered with that lookup's 404
/// `ResourceNotFoundException` whatever content the request carries, and nothing is created.
///
/// The rows are each bound the create owns crossed with both spellings the modelled
/// `BenefitIdentifier` admits for a benefit nothing answers to
/// (`^(arn:.+|ben-[0-9a-z]{14})$`, `smithy_query(query="shape",shape="BenefitId")`): the
/// bare id, and the ARN this service issues for a benefit of this catalog.
#[tokio::test]
async fn the_benefit_lookup_outranks_a_bound_this_service_owns() {
    let harness = Harness::new();
    let snapshot = store_snapshot(&harness);
    let unheld: [(&str, String); 2] = [
        ("a bare benefit id no catalog holds", UNKNOWN_BENEFIT.to_string()),
        (
            "a benefit ARN no catalog holds",
            benefit_arn(REGION, CATALOG, UNKNOWN_BENEFIT),
        ),
    ];
    for (form, identifier) in &unheld {
        for row in create_rows(identifier) {
            let case = format!("{form}, {}", row.case);
            assert_benefit_not_found(&harness, &case, &row.body, identifier).await;
        }
    }
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a create refused by the benefit lookup must change no stored record"
    );
}

/// The benefit's own `BenefitStatus` outranks them too: a create for a benefit the catalog
/// no longer offers is answered about that benefit — 400 `ValidationException` naming
/// `benefitIdentifier`, with the business-rule reason — even when the content it carries
/// breaks a bound this service owns.
#[tokio::test]
async fn the_benefits_status_outranks_a_bound_this_service_owns() {
    let harness = Harness::new();
    let (withdrawn_catalog, withdrawn_id, withdrawn_status) = withdrawn_benefit(&harness).await;
    let snapshot = store_snapshot(&harness);
    // The requirement states the status the record is in, which is the service's own data.
    let requirement = format!(
        "Member must name a benefit the catalog offers, which a {withdrawn_status} benefit is not"
    );
    for row in create_rows(&withdrawn_id) {
        let case = format!("a {withdrawn_status} benefit, {}", row.case);
        let body = with_catalog(&row.body, withdrawn_catalog);
        let (status, out) = harness.call(row.operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the benefit's own 400, got {status} with {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {out:?}"
        );
        let message = message_of(&out)
            .unwrap_or_else(|| panic!("case {case:?}: the refusal carries no Message: {out:?}"));
        assert_validation_invariants(&case, &message);
        let expected = one(&clause("benefitIdentifier", &requirement));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert_eq!(
            out["Reason"],
            json!(VALIDATION_REASON_BUSINESS),
            "case {case:?}: expected the business-rule reason, got {out:?}"
        );
    }
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a create refused for the benefit it names must change no stored record"
    );
}

/// A spent `ClientToken` outranks them as well: a DIFFERENT create carrying a token another
/// create already spent is refused as the reuse it is — 409 `ConflictException` in AWS's
/// words for this error class — whatever content it carries, while the SAME bodies under a
/// token nothing spent are answered by the bound itself.
#[tokio::test]
async fn a_spent_client_token_outranks_a_bound_this_service_owns() {
    let harness = Harness::new();
    let benefit_identifier = text("seed", &harness.active_benefit().await, "Id");
    const SPENT: &str = "spent-token-order-seed";
    harness
        .create(
            "seed",
            &json!({
                "Catalog": CATALOG,
                "ClientToken": SPENT,
                "BenefitIdentifier": benefit_identifier,
                "Name": "spent-token-order",
            }),
        )
        .await;
    let snapshot = store_snapshot(&harness);

    // Each row is a create whose every modelled constraint is satisfied, whose benefit is
    // the ACTIVE one the seed applied for, and which differs from the seed in the content
    // the bound refuses — so the only refusals left for it are the token's and the bound's.
    for row in create_rows(&benefit_identifier) {
        let case = format!("a token already spent, {}", row.case);
        let body = with_client_token(&row.body, SPENT);
        assert_state_gate_refused(
            &harness,
            &case,
            row.operation,
            &body,
            IDEMPOTENT_PARAMETER_MISMATCH,
        )
        .await;
    }
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a create refused as a token reuse must change no stored record"
    );

    // The other side of the order, so the table pins a decision and not a constant: the
    // same bodies under a fresh token are answered by the bound this service owns.
    for (index, row) in create_rows(&benefit_identifier).into_iter().enumerate() {
        let case = format!("a token nothing spent, {}", row.case);
        let body = with_client_token(&row.body, &format!("spent-token-order-fresh-{index}"));
        let (status, out) = harness.call(row.operation, &body).await;
        assert_own_bound_refused(&case, status, &out, row.member, &row.requirement);
    }
    assert_eq!(
        store_snapshot(&harness),
        snapshot,
        "a create refused by a bound this service owns must change no stored record"
    );
}
