// SPDX-License-Identifier: CC0-1.0

//! The ONE construction of the stale-revision refusal, driven end to end over the wire
//! through both operations that check a revision.
//!
//! The rule under test: a write that names any revision other than the one the stored
//! benefit application is at is refused with the single `ConflictException` (HTTP 409) that
//! `service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice`'s
//! `state::revision_conflict_refusal` builds — the optimistic-concurrency gate and the
//! refusal it is answered with are one construction, as the sibling state gate
//! (`state::terminal_change_refusal`) already is, so the wire answer of both revision
//! checkers moves with that one helper and neither can compare the revision or word the
//! refusal its own way.
//!
//! The rows span the class rather than one call: both operations that make the check
//! (`UpdateBenefitApplication` and `AmendBenefitApplication`, each of which carried its own
//! hand-rolled copy of the comparison) crossed with the forms a request's `Revision` can
//! take around the stored one — the same number spelled differently, no revision at all, a
//! revision the record has left behind, one it has not reached, and a value that is no
//! number — in every catalog the service holds. The other side of the rule has its own
//! test: the stored revision itself is refused by the same construction nowhere, and both
//! operations are served and advance the record.
//!
//! Every expected message is read out of that one construction itself, against the live
//! store this suite's emulator runs on, so a change to what it builds changes what every
//! row must answer and no row can pass against a handler carrying its own copy of the gate.
//!
//! Every assertion goes through `MultiServiceRouter::dispatch` with `awsJson1_0` bodies,
//! `POST /` and `X-Amz-Target: PartnerCentralBenefitsService.<Operation>`, so what it pins
//! is the assembled emulator's HTTP behaviour rather than an internal helper.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::state::{
    revision_conflict_message, revision_conflict_refusal, service_state, SEEDED_CATALOGS,
};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// This service's sigv4 signing name, the 4th field of the credential scope the router
/// resolves the service from (the crate's `OPERATIONS.md`, "Wire protocol").
const SIGNING_NAME: &str = "partnercentral-benefits";

/// The `X-Amz-Target` prefix the service answers on (same source).
const TARGET_PREFIX: &str = "PartnerCentralBenefitsService";

/// The region every request below signs for.
const REGION: &str = "us-west-2";

/// The access key id every request below is signed with.
const ACCESS_KEY_ID: &str = "AKIDEXAMPLE";

/// The revision each application below sits at when its revision-checking call is made:
/// the create mints revision 1 and one accepted update advances it, so a request naming
/// `"1"` is naming a revision the record has left behind.
const STORED_REVISION: &str = "2";

/// The forms a request's `Revision` can take while the record sits at [`STORED_REVISION`]
/// and is NOT the revision it is at: the same number written differently (a leading zero,
/// surrounding space, a sign, a decimal point), none at all, the revision the record has
/// left behind, one it has not reached, and a value that is no number.
///
/// `Revision` is a `required` `String` with no modelled constraint on either operation
/// (`smithy_query query=operation operation=UpdateBenefitApplication,AmendBenefitApplication`),
/// so every one of these reaches the gate verbatim rather than being refused earlier.
const STALE_REVISIONS: &[&str] = &["02", " 2", "2 ", "+2", "2.0", "", "1", "3", "two"];

/// One emulator holding this service, mounted the way the router mounts it.
struct Harness {
    router: MultiServiceRouter,
    /// The same engine the registered service holds, so the shared gate can be asked
    /// directly what it builds for the stored application a row is about.
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    /// An emulator whose one account holds an active AWS partner benefit, so this service's
    /// entitlement gate admits its requests and every row reaches the revision gate under
    /// test.
    fn entitled() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        // The API models no partner registration, so an entitled account is recorded in
        // process here, through the shared engine.
        service_state(&*engine)
            .expect("the in-memory engine carries this service's state")
            .lock()
            .grant_partner_entitlement(engine::EMULATOR_ACCOUNT_ID);
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below
        // is not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Call one operation and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={ACCESS_KEY_ID}/20261204/{REGION}/\
                     {SIGNING_NAME}/aws4_request, SignedHeaders=host;x-amz-target, \
                     Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Call one operation that must answer 200, and return its body.
    async fn ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, out) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {operation} to answer 200, got {status} with {out:?}"
        );
        out
    }

    /// The id of the first `ACTIVE` benefit of `catalog`, which every create applies for.
    async fn active_benefit(&self, case: &str, catalog: &str) -> String {
        let out = self
            .ok(case, "ListBenefits", &json!({ "Catalog": catalog }))
            .await;
        let active = out["BenefitSummaries"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: ListBenefits returned no list: {out:?}"))
            .iter()
            .find(|benefit| benefit["Status"] == json!("ACTIVE"))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: {catalog:?} holds no ACTIVE benefit: {out:?}")
            });
        text(case, &active, "Id")
    }

    /// Create one draft application in `catalog` and advance it with one accepted update,
    /// so it sits at [`STORED_REVISION`]. Returns its id.
    async fn application_at_the_stored_revision(
        &self,
        case: &str,
        catalog: &str,
        token: &str,
    ) -> String {
        let benefit = self.active_benefit(case, catalog).await;
        let created = self
            .ok(
                case,
                "CreateBenefitApplication",
                &json!({
                    "Catalog": catalog,
                    "ClientToken": format!("seed-{token}"),
                    "BenefitIdentifier": benefit,
                    "Name": "the application the one-construction revision gate is asserted on",
                }),
            )
            .await;
        let id = text(case, &created, "Id");
        let advanced = self
            .ok(
                case,
                "UpdateBenefitApplication",
                &json!({
                    "Catalog": catalog,
                    "ClientToken": format!("advance-{token}"),
                    "Identifier": id,
                    "Revision": text(case, &created, "Revision"),
                    "Description": "advanced past the revision the create minted",
                }),
            )
            .await;
        let revision = text(case, &advanced, "Revision");
        assert_eq!(
            revision, STORED_REVISION,
            "case {case:?}: expected the accepted update to leave the record at revision \
             {STORED_REVISION}, got {revision:?}"
        );
        id
    }

    /// Read one stored application back over the wire.
    async fn get(&self, case: &str, catalog: &str, identifier: &str) -> Value {
        self.ok(
            case,
            "GetBenefitApplication",
            &json!({ "Catalog": catalog, "Identifier": identifier }),
        )
        .await
    }

    /// What the ONE shared construction builds for a write naming `requested` on the stored
    /// application `identifier`, read against this emulator's live store — and `None` when
    /// that is the revision the record is at.
    fn gate(&self, case: &str, catalog: &str, identifier: &str, requested: &str) -> Option<String> {
        let state =
            service_state(&*self.engine).expect("the in-memory engine carries this service's state");
        let store = state.lock();
        let application = store
            .require_application(catalog, identifier)
            .unwrap_or_else(|refusal| {
                panic!("case {case:?}: the store must hold {identifier:?}, got {refusal:?}")
            });
        revision_conflict_refusal(application, requested).map(|refusal| refusal.message)
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// The message an error body carries, under the member name this service's modelled errors
/// declare.
fn message_of(body: &Value) -> Option<String> {
    body.get("Message")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// One member of a response body, as text.
fn text(case: &str, body: &Value, member: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries no {member}: {body:?}"))
        .to_string()
}

/// One well-formed request per operation that checks a revision, each a change to the same
/// stored record that the gate decides on: the two operations whose comparison the single
/// construction replaces.
fn revision_checking_requests(
    catalog: &str,
    identifier: &str,
    revision: &str,
    token: &str,
) -> Vec<(&'static str, Value)> {
    vec![
        (
            "UpdateBenefitApplication",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("update-{token}"),
                "Identifier": identifier,
                "Revision": revision,
                "Name": "the name the gate decides about",
            }),
        ),
        (
            "AmendBenefitApplication",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("amend-{token}"),
                "Identifier": identifier,
                "Revision": revision,
                "AmendmentReason": "the partner corrected the application",
                "Amendments": [{ "FieldPath": "Name", "NewValue": "the name the gate decides about" }],
            }),
        ),
    ]
}

/// Both operations that check a revision answer a write naming one the record is not at
/// with exactly the refusal the ONE construction builds, and persist nothing.
#[tokio::test]
async fn every_stale_revision_write_answers_the_one_constructions_refusal() {
    let harness = Harness::entitled();
    for (catalog_index, catalog) in SEEDED_CATALOGS.iter().enumerate() {
        for (operation_index, operation) in revision_checking_requests(catalog, "id", "1", "shape")
            .into_iter()
            .map(|(operation, _)| operation)
            .enumerate()
        {
            let row = format!("{catalog}, {operation}");
            let token = format!("stale-{catalog_index}-{operation_index}");
            let id = harness
                .application_at_the_stored_revision(&row, catalog, &token)
                .await;
            // Every row below is refused, so the record stays at the revision the seed
            // left it at and one application serves the whole form table.
            let before = harness.get(&row, catalog, &id).await;

            for (form_index, requested) in STALE_REVISIONS.iter().enumerate() {
                let case = format!("{row} naming revision {requested:?}");
                let expected = harness.gate(&case, catalog, &id, requested).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the one construction must refuse a write naming a \
                         revision the record is not at"
                    )
                });
                let body = revision_checking_requests(
                    catalog,
                    &id,
                    requested,
                    &format!("{token}-{form_index}"),
                )
                .into_iter()
                .find(|(name, _)| *name == operation)
                .map(|(_, body)| body)
                .unwrap_or_else(|| panic!("case {case:?}: the table must hold {operation}"));

                let (http, out) = harness.call(operation, &body).await;
                assert_eq!(
                    http, 409,
                    "case {case:?}: expected 409, got {http} with {out:?}"
                );
                assert_eq!(
                    error_code(&out),
                    "ConflictException",
                    "case {case:?}: expected ConflictException, got {out:?}"
                );
                let message = message_of(&out).unwrap_or_else(|| {
                    panic!("case {case:?}: the answer carries no message: {out:?}")
                });
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected the one construction's refusal {expected:?}, got \
                     {message:?}"
                );
                // That refusal is worded as every revision refusal of this service is: the
                // stored revision first, the requested one second.
                assert_eq!(
                    message,
                    revision_conflict_message(&id, STORED_REVISION, requested),
                    "case {case:?}: the refusal must be worded as every revision refusal of \
                     this service is, got {message:?}"
                );
                let after = harness.get(&case, catalog, &id).await;
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused write must persist nothing, got {after:?}"
                );
            }
        }
    }
}

/// The other side of the rule: the revision the record IS at is refused by the same
/// construction nowhere, and both operations are served and advance the record — so the
/// gate cannot have widened past the comparison it is about.
///
/// Each row gets its own application, so one row's accepted write cannot decide the next
/// row's answer.
#[tokio::test]
async fn a_write_naming_the_stored_revision_is_refused_by_no_gate() {
    let harness = Harness::entitled();
    for (catalog_index, catalog) in SEEDED_CATALOGS.iter().enumerate() {
        for (operation_index, (operation, _)) in
            revision_checking_requests(catalog, "id", "1", "shape")
                .into_iter()
                .enumerate()
        {
            let row = format!("{catalog}, {operation}");
            let token = format!("current-{catalog_index}-{operation_index}");
            let id = harness
                .application_at_the_stored_revision(&row, catalog, &token)
                .await;

            let refusal = harness.gate(&row, catalog, &id, STORED_REVISION);
            assert!(
                refusal.is_none(),
                "case {row:?}: the one construction must refuse no write naming the revision \
                 the record is at, got {refusal:?}"
            );

            let body = revision_checking_requests(catalog, &id, STORED_REVISION, &token)
                .into_iter()
                .find(|(name, _)| *name == operation)
                .map(|(_, body)| body)
                .unwrap_or_else(|| panic!("case {row:?}: the table must hold {operation}"));
            let (http, out) = harness.call(operation, &body).await;
            assert_eq!(
                http, 200,
                "case {row:?}: expected the write to be served, got {http} with {out:?}"
            );

            let after = harness.get(&row, catalog, &id).await;
            let advanced = text(&row, &after, "Revision");
            assert_ne!(
                advanced, STORED_REVISION,
                "case {row:?}: an accepted write must advance the stored revision, got \
                 {advanced:?}"
            );
        }
    }
}
