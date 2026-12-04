// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the notebooks of a project: `CreateNotebook`, which records
//! one, and `GetNotebook`, which reports it back.
//!
//! Every case asserts on the HTTP answer alone, so a handler that answered from anything
//! other than the stored notebook fails here. The rules these suites pin, each over a
//! TABLE of inputs:
//!
//! 1. A create PERSISTS the notebook it was asked for and answers it from that record, so
//!    a later read of the same notebook reports exactly the same thing — whatever members
//!    the create carried.
//! 2. A notebook nothing has acted on yet carries the state a create settles it in: it is
//!    `ACTIVE`, has no cells, and has never been updated.
//! 3. The `@idempotencyToken` identifies ONE request: a repeat carrying the same token and
//!    the same request answers with the notebook the first call created, and the same
//!    token carrying a request that differs in ANY member is refused with a 409
//!    `ConflictException`.
//! 4. A token is scoped to the domain it was used in, so the same token in another domain
//!    creates that domain's own notebook.
//! 5. The prerequisites are read from the store: a notebook can only be created in a
//!    domain this emulator holds, owned by a project of that domain, and only a `type` the
//!    model declares is accepted.

use crate::harness::{Answer, Emulator};
use serde_json::{json, Value};
use service_com_amazonaws_datazone_datazone::state::{
    NOTEBOOK_STATUS_ACTIVE, NOT_FULLY_IDENTICAL_REQUEST_MESSAGE,
};

/// `NotebookName`'s modelled maximum length, 1..256 (smithy_query shape="NotebookName").
const NOTEBOOK_NAME_MAX_LEN: usize = 256;

/// The `NotebookType` members the model declares (smithy_query shape="NotebookType").
const NOTEBOOK_TYPES: &[&str] = &["DATA", "SQL"];

/// Send one `CreateNotebook` for `domain`.
async fn create(dz: &Emulator, domain: &str, body: Value) -> Answer {
    dz.call(
        "POST",
        &format!("/v2/domains/{domain}/notebooks"),
        Some(body),
    )
    .await
}

/// Send one `GetNotebook` for `notebook` of `domain`.
async fn get(dz: &Emulator, domain: &str, notebook: &str) -> Answer {
    dz.call(
        "GET",
        &format!("/v2/domains/{domain}/notebooks/{notebook}"),
        None,
    )
    .await
}

/// A create body carrying only the members the operation requires, so a case states just
/// what it is about.
fn create_body(name: &str, project: &str) -> Value {
    json!({ "name": name, "owningProjectIdentifier": project })
}

/// `body` with `member` set to `value`.
fn with(mut body: Value, member: &str, value: Value) -> Value {
    body.as_object_mut()
        .expect("a create body is an object")
        .insert(member.to_string(), value);
    body
}

/// One create this suite sends, named for what it carries beyond the required members.
struct CreateCase {
    label: String,
    body: Value,
}

/// The creates rule 1 is asserted over: the rows differ along which OPTIONAL members the
/// request carries, the size of the maps it sends and the length of the name — the name's
/// published bounds (1 and 256 characters) included.
fn create_cases(project: &str) -> Vec<CreateCase> {
    let mut cases = vec![
        CreateCase {
            label: "the required members alone".to_string(),
            body: create_body("plain notebook", project),
        },
        CreateCase {
            label: "a description".to_string(),
            body: with(
                create_body("described notebook", project),
                "description",
                json!("what this notebook is for"),
            ),
        },
        CreateCase {
            label: "one metadata entry".to_string(),
            body: with(
                create_body("metadata notebook", project),
                "metadata",
                json!({ "owner": "analytics" }),
            ),
        },
        CreateCase {
            label: "several metadata entries and sensitive parameters".to_string(),
            body: with(
                with(
                    create_body("parameterised notebook", project),
                    "metadata",
                    json!({ "owner": "analytics", "team": "data", "tier": "gold" }),
                ),
                "parameters",
                json!({ "warehouse": "dev", "rows": "100" }),
            ),
        },
        CreateCase {
            label: "an empty metadata map, which is not an absent one".to_string(),
            body: with(
                create_body("empty metadata notebook", project),
                "metadata",
                json!({}),
            ),
        },
        CreateCase {
            label: "a one-character name, the shortest the model admits".to_string(),
            body: create_body("n", project),
        },
        CreateCase {
            label: format!("a {NOTEBOOK_NAME_MAX_LEN}-character name, the longest the model admits"),
            body: create_body(&"n".repeat(NOTEBOOK_NAME_MAX_LEN), project),
        },
    ];
    // Every type the model declares, so no member of that enum is left untested.
    for notebook_type in NOTEBOOK_TYPES {
        cases.push(CreateCase {
            label: format!("a {notebook_type} notebook"),
            body: with(
                create_body(&format!("{notebook_type} notebook"), project),
                "type",
                json!(notebook_type),
            ),
        });
    }
    cases
}

/// RULES 1 and 2: the create persists what it was asked for, answers it from that record,
/// and a later read reports the same notebook — whatever the create carried.
#[tokio::test]
async fn a_created_notebook_is_read_back_exactly_as_it_was_stored() {
    let dz = Emulator::new();
    let domain = dz.available_domain("notebook-round-trip").await;
    let project = dz.project(&domain, "notebook round trip").await;

    for case in create_cases(&project) {
        let created = create(&dz, &domain, case.body.clone()).await;
        assert_eq!(
            created.status, 201,
            "case {:?}: creating the notebook expected 201, got {} {:?}",
            case.label, created.status, created.body
        );
        let id = created.s("id");

        // The members the request named are reported back as sent.
        for member in ["name", "description", "type", "metadata", "parameters"] {
            let asked = case.body.get(member);
            let answered = created.body.get(member);
            assert_eq!(
                answered, asked,
                "case {:?}: member {member:?} expected {asked:?}, got {answered:?}",
                case.label
            );
        }
        // And the members the SERVICE decides.
        assert_eq!(
            (
                created.s("domainId"),
                created.s("owningProjectId"),
                created.s("status")
            ),
            (domain.clone(), project.clone(), NOTEBOOK_STATUS_ACTIVE.to_string()),
            "case {:?}: expected the notebook in {domain:?}/{project:?} and {NOTEBOOK_STATUS_ACTIVE}, got {:?}",
            case.label,
            created.body
        );
        assert_eq!(
            created.body.get("cellOrder"),
            Some(&json!([])),
            "case {:?}: a freshly created notebook expected no cells, got {:?}",
            case.label,
            created.body
        );
        assert!(
            created.body.get("createdAt").is_some() && created.body.get("createdBy").is_some(),
            "case {:?}: expected the create to report who created the notebook and when, got {:?}",
            case.label,
            created.body
        );
        // Nothing has updated it, so no update is reported.
        for member in ["updatedAt", "updatedBy", "lockedBy", "computeId", "error"] {
            assert!(
                created.body.get(member).is_none(),
                "case {:?}: a freshly created notebook expected no {member:?}, got {:?}",
                case.label,
                created.body
            );
        }

        let read = get(&dz, &domain, &id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: reading notebook {id:?} back expected 200, got {} {:?}",
            case.label, read.status, read.body
        );
        assert_eq!(
            read.body, created.body,
            "case {:?}: the read expected the created notebook {:?}, got {:?}",
            case.label, created.body, read.body
        );
    }
}

/// RULE 3: the same token and the same request is a RETRY — it answers with the notebook
/// the first call created and mints nothing further.
#[tokio::test]
async fn a_repeated_client_token_creates_no_second_notebook() {
    let dz = Emulator::new();
    let domain = dz.available_domain("notebook-idempotency").await;
    let project = dz.project(&domain, "notebook idempotency").await;

    let body = with(
        with(
            create_body("retried notebook", &project),
            "metadata",
            json!({ "owner": "analytics" }),
        ),
        "clientToken",
        json!("one-token-for-one-notebook"),
    );

    let first = create(&dz, &domain, body.clone()).await;
    assert_eq!(
        first.status, 201,
        "the first create expected 201, got {} {:?}",
        first.status, first.body
    );
    let replay = create(&dz, &domain, body.clone()).await;
    assert_eq!(
        (replay.status, replay.s("id")),
        (201, first.s("id")),
        "the replay expected the first notebook {:?} again, got {} {:?}",
        first.s("id"),
        replay.status,
        replay.body
    );
    assert_eq!(
        replay.body, first.body,
        "the replay expected the first answer {:?}, got {:?}",
        first.body, replay.body
    );

    // Another token for the same request is another request, so it creates its own
    // notebook — which is what makes the replay above a retry rather than a refusal.
    let other = create(
        &dz,
        &domain,
        with(body.clone(), "clientToken", json!("another-token")),
    )
    .await;
    assert_eq!(
        other.status, 201,
        "a create under another token expected 201, got {} {:?}",
        other.status, other.body
    );
    assert_ne!(
        other.s("id"),
        first.s("id"),
        "a create under another token expected a notebook of its own, got {:?}",
        other.body
    );

    // RULE 4: the token is scoped to its domain, so the same token elsewhere creates that
    // domain's own notebook.
    let elsewhere = dz.available_domain("notebook-idempotency-elsewhere").await;
    let elsewhere_project = dz.project(&elsewhere, "notebook idempotency").await;
    let scoped = create(
        &dz,
        &elsewhere,
        with(
            body.clone(),
            "owningProjectIdentifier",
            json!(elsewhere_project),
        ),
    )
    .await;
    assert_eq!(
        (scoped.status, scoped.s("domainId")),
        (201, elsewhere.clone()),
        "the same token in another domain expected that domain's own notebook, got {} {:?}",
        scoped.status,
        scoped.body
    );
    assert_ne!(
        scoped.s("id"),
        first.s("id"),
        "the same token in another domain expected a notebook of its own, got {:?}",
        scoped.body
    );
}

/// RULE 3: the same token carrying a request that differs in ANY member is a second
/// request claiming an identity that is taken, and is refused with a 409.
///
/// The rows differ along WHICH member of the request differs — every member a create
/// describes the notebook by (smithy_query operation="CreateNotebook"), each changed in
/// turn, including a member the first request did not carry at all.
#[tokio::test]
async fn reusing_a_client_token_for_another_request_conflicts() {
    let dz = Emulator::new();
    let domain = dz.available_domain("notebook-token-conflict").await;
    let project = dz.project(&domain, "notebook token conflict").await;
    let sibling = dz.project(&domain, "notebook token conflict sibling").await;

    let token = "one-token-many-requests";
    let first_body = with(
        with(
            with(
                with(
                    create_body("first notebook", &project),
                    "description",
                    json!("the first request"),
                ),
                "type",
                json!("DATA"),
            ),
            "metadata",
            json!({ "owner": "analytics" }),
        ),
        "clientToken",
        json!(token),
    );

    let first = create(&dz, &domain, first_body.clone()).await;
    assert_eq!(
        first.status, 201,
        "the first create expected 201, got {} {:?}",
        first.status, first.body
    );

    let rows: &[(&str, &str, Value)] = &[
        ("another name", "name", json!("second notebook")),
        (
            "another description",
            "description",
            json!("the second request"),
        ),
        ("another type", "type", json!("SQL")),
        (
            "another owning project",
            "owningProjectIdentifier",
            json!(sibling),
        ),
        (
            "other metadata",
            "metadata",
            json!({ "owner": "engineering" }),
        ),
        (
            "parameters the first request did not carry",
            "parameters",
            json!({ "warehouse": "dev" }),
        ),
    ];

    for (case, member, value) in rows {
        let refused = create(
            &dz,
            &domain,
            with(first_body.clone(), member, value.clone()),
        )
        .await;
        assert_eq!(
            (
                refused.status,
                refused.error_code.as_str(),
                refused.s("message").as_str()
            ),
            (409, "ConflictException", NOT_FULLY_IDENTICAL_REQUEST_MESSAGE),
            "case {case:?}: expected a 409 ConflictException {NOT_FULLY_IDENTICAL_REQUEST_MESSAGE:?}, got {} {:?}",
            refused.status,
            refused.body
        );
    }

    // The notebook the token stands for is untouched by every refusal above: it still
    // reads back as the first request created it.
    let read = get(&dz, &domain, &first.s("id")).await;
    assert_eq!(
        read.body, first.body,
        "the refused repeats expected to leave the first notebook {:?} alone, got {:?}",
        first.body, read.body
    );
}

/// RULE 5: the prerequisites and the modelled member sets are read from the store and the
/// model, so a request naming something neither holds is refused rather than served.
///
/// The rows differ along WHAT the request gets wrong: the domain, the owning project, the
/// notebook being read, and the type.
#[tokio::test]
async fn a_notebook_request_naming_what_the_store_does_not_hold_is_refused() {
    let dz = Emulator::new();
    let domain = dz.available_domain("notebook-prerequisites").await;
    let project = dz.project(&domain, "notebook prerequisites").await;

    // A domain this emulator serves no record of: a DataZone permission is held ON a
    // domain, so the caller holds none and the request is denied before any lookup.
    let denied = create(
        &dz,
        "dzd_notadomainatall",
        create_body("orphan notebook", &project),
    )
    .await;
    assert_eq!(
        (denied.status, denied.error_code.as_str()),
        (403, "AccessDeniedException"),
        "an unknown domain expected a 403 AccessDeniedException, got {} {:?}",
        denied.status,
        denied.body
    );
    let read_denied = get(&dz, "dzd_notadomainatall", "notanotebook").await;
    assert_eq!(
        (read_denied.status, read_denied.error_code.as_str()),
        (403, "AccessDeniedException"),
        "reading in an unknown domain expected a 403 AccessDeniedException, got {} {:?}",
        read_denied.status,
        read_denied.body
    );

    // A project that is not in the domain cannot own a notebook.
    let no_project = create(
        &dz,
        &domain,
        create_body("projectless notebook", "notaproject"),
    )
    .await;
    assert_eq!(
        (no_project.status, no_project.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "an unknown owning project expected a 404 ResourceNotFoundException, got {} {:?}",
        no_project.status,
        no_project.body
    );

    // A notebook the domain does not hold is not found — including one this domain never
    // held because it belongs to another domain.
    let missing = get(&dz, &domain, "notanotebook").await;
    assert_eq!(
        (missing.status, missing.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "an unknown notebook expected a 404 ResourceNotFoundException, got {} {:?}",
        missing.status,
        missing.body
    );
    let elsewhere = dz.available_domain("notebook-prerequisites-elsewhere").await;
    let elsewhere_project = dz.project(&elsewhere, "notebook prerequisites").await;
    let created_elsewhere = create(
        &dz,
        &elsewhere,
        create_body("other domain notebook", &elsewhere_project),
    )
    .await;
    assert_eq!(
        created_elsewhere.status, 201,
        "creating the other domain's notebook expected 201, got {} {:?}",
        created_elsewhere.status, created_elsewhere.body
    );
    let across = get(&dz, &domain, &created_elsewhere.s("id")).await;
    assert_eq!(
        (across.status, across.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "another domain's notebook expected a 404 ResourceNotFoundException, got {} {:?}",
        across.status,
        across.body
    );

    // A `type` outside the member set the model declares is bad input, not a notebook.
    let bad_type = create(
        &dz,
        &domain,
        with(
            create_body("typeless notebook", &project),
            "type",
            json!("SPREADSHEET"),
        ),
    )
    .await;
    assert_eq!(
        (bad_type.status, bad_type.error_code.as_str()),
        (400, "ValidationException"),
        "a type outside the modelled enum expected a 400 ValidationException, got {} {:?}",
        bad_type.status,
        bad_type.body
    );
}
