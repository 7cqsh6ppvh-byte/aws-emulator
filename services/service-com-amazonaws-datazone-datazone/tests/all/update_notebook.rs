// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `UpdateNotebook`.
//!
//! Every case drives the service the way a client does — a real `restJson1` request
//! through the router, with only the response body as evidence — and reuses the `Emulator`
//! harness from [`crate::harness`], so nothing here reaches into `crate::state` and a
//! handler answering from a hardcoded value would fail.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. `UpdateNotebook` is a PATCH of the stored notebook: a member the request carries
//!    replaces the stored value, a member it omits leaves the stored value untouched, and
//!    the answer is what the next `GetNotebook` reports.
//! 2. A member whose value is a collection is REPLACED, never merged: the stored
//!    `metadata`, `parameters` and `cellOrder` become exactly what the patch carried,
//!    emptying included.
//! 3. The update is what sets `updatedBy`/`updatedAt`; `createdBy`/`createdAt`,
//!    `owningProjectId` and `domainId` belong to the create and survive it.
//! 4. The notebook must exist in the named domain, which must itself still be there, and a
//!    domain this store serves no record of is refused before any lookup.
//! 5. A patch outside the modelled constraints is refused, and a refused patch leaves the
//!    stored notebook exactly as it was.

use crate::harness::Emulator;
use serde_json::{json, Map, Value};
// The `NotebookStatus` member a create settles a notebook in, as the service stores it, so
// a drift between the constant and the value on the wire fails here.
use service_com_amazonaws_datazone_datazone::state::NOTEBOOK_STATUS_ACTIVE;

/// The DataZone user every call here is attributed to: the user this emulator
/// authenticates every caller as, read from the service's own constant so a drift between
/// it and the value on the wire fails here.
const CALLER: &str = service_com_amazonaws_datazone_datazone::state::CALLER_USER_PROFILE_ID;

/// The `NotebookStatus` members the model declares (smithy_query shape="NotebookStatus").
const NOTEBOOK_STATUSES: &[&str] = &["ACTIVE", "ARCHIVED", "SYNC_IN_PROGRESS", "SYNC_FAILED"];

/// The `NotebookType` members the model declares (smithy_query shape="NotebookType").
const NOTEBOOK_TYPES: &[&str] = &["DATA", "SQL"];

/// `NotebookName`'s modelled maximum length, 1..256 (smithy_query shape="NotebookName").
const NAME_MAX_LEN: usize = 256;

/// `Description`'s modelled maximum length, ..2048 (smithy_query shape="Description").
const DESCRIPTION_MAX_LEN: usize = 2048;

/// `Metadata`'s and `Parameters`' modelled maximum entry count, ..50 (smithy_query
/// operation="UpdateNotebook" — both maps are `len ..50`).
const MAP_MAX_ENTRIES: usize = 50;

/// `CellOrder`'s modelled maximum length, 0..200 (smithy_query shape="CellOrder").
const CELL_ORDER_MAX_LEN: usize = 200;

/// One `UpdateNotebook` case: the notebook the patch is applied to, the patch, and the
/// record the notebook must carry afterwards.
struct PatchCase {
    label: String,
    /// The `CreateNotebook` body, less `owningProjectIdentifier`.
    create: Value,
    /// The `UpdateNotebook` body.
    patch: Value,
    /// The members the notebook must report afterwards, and their values.
    expect: Value,
    /// The members the notebook must report as ABSENT afterwards.
    expect_absent: Vec<&'static str>,
}

/// A map of `count` entries, so a case can state a map at a published bound without
/// writing it out.
fn map_of(count: usize, value: &str) -> Value {
    let mut map = Map::new();
    for index in 0..count {
        map.insert(format!("key{index:02}"), json!(format!("{value}{index}")));
    }
    Value::Object(map)
}

/// `count` cells, as `cellOrder` carries them. `CellInformation` declares no members
/// (smithy_query shape="CellInformation"), so one cell is an empty object and the list's
/// LENGTH is what a patch of it changes.
fn cells(count: usize) -> Value {
    Value::Array(vec![json!({}); count])
}

/// The cases rule 1 is asserted over: the rows differ along WHICH members the patch
/// carries (none, one, every one of them), the kind of each member's value (string, enum,
/// map, list, structure) and the published bounds of those values.
fn patch_cases() -> Vec<PatchCase> {
    let mut cases = vec![
        PatchCase {
            label: "a name at `NotebookName`'s 1-character minimum".to_string(),
            create: json!({
                "name": "the stored one",
                "description": "the stored text",
                "type": "DATA",
            }),
            patch: json!({ "name": "n" }),
            expect: json!({
                "name": "n",
                "description": "the stored text",
                "type": "DATA",
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["metadata", "parameters", "environmentConfiguration"],
        },
        PatchCase {
            label: format!("a name at `NotebookName`'s {NAME_MAX_LEN}-character maximum"),
            create: json!({ "name": "renamed", "metadata": { "owner": "analytics" } }),
            patch: json!({ "name": "n".repeat(NAME_MAX_LEN) }),
            expect: json!({
                "name": "n".repeat(NAME_MAX_LEN),
                "metadata": { "owner": "analytics" },
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "type", "parameters"],
        },
        PatchCase {
            label: format!(
                "a description at `Description`'s {DESCRIPTION_MAX_LEN}-character maximum"
            ),
            create: json!({ "name": "described", "description": "the old text" }),
            patch: json!({ "description": "d".repeat(DESCRIPTION_MAX_LEN) }),
            expect: json!({
                "name": "described",
                "description": "d".repeat(DESCRIPTION_MAX_LEN),
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["type", "metadata", "parameters"],
        },
        PatchCase {
            label: "a description emptied to `Description`'s 0-character minimum".to_string(),
            create: json!({ "name": "emptied", "description": "the old text" }),
            patch: json!({ "description": "" }),
            expect: json!({
                "name": "emptied",
                "description": "",
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["type", "metadata", "parameters"],
        },
        PatchCase {
            label: "a type replacing the one the create named".to_string(),
            create: json!({ "name": "retyped", "type": "DATA" }),
            patch: json!({ "type": "SQL" }),
            expect: json!({
                "name": "retyped",
                "type": "SQL",
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "metadata", "parameters"],
        },
        PatchCase {
            label: "a type on a notebook the create left without one".to_string(),
            create: json!({ "name": "typeless" }),
            patch: json!({ "type": "DATA" }),
            expect: json!({
                "name": "typeless",
                "type": "DATA",
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "metadata", "parameters"],
        },
        PatchCase {
            label: "cells added to a notebook the create left empty".to_string(),
            create: json!({ "name": "three cells" }),
            patch: json!({ "cellOrder": cells(3) }),
            expect: json!({
                "name": "three cells",
                "cellOrder": cells(3),
                "status": NOTEBOOK_STATUS_ACTIVE,
            }),
            expect_absent: vec!["description", "type", "metadata", "parameters"],
        },
        PatchCase {
            label: format!("a cell order at `CellOrder`'s {CELL_ORDER_MAX_LEN}-cell maximum"),
            create: json!({ "name": "a full notebook" }),
            patch: json!({ "cellOrder": cells(CELL_ORDER_MAX_LEN) }),
            expect: json!({
                "name": "a full notebook",
                "cellOrder": cells(CELL_ORDER_MAX_LEN),
                "status": NOTEBOOK_STATUS_ACTIVE,
            }),
            expect_absent: vec!["description", "type", "metadata", "parameters"],
        },
        PatchCase {
            label: "metadata replacing every entry the create stored".to_string(),
            create: json!({
                "name": "remapped",
                "metadata": { "owner": "analytics", "team": "data" },
            }),
            patch: json!({ "metadata": { "tier": "gold" } }),
            expect: json!({
                "name": "remapped",
                "metadata": { "tier": "gold" },
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "type", "parameters"],
        },
        PatchCase {
            label: format!("metadata at the modelled {MAP_MAX_ENTRIES}-entry maximum"),
            create: json!({ "name": "fully described", "metadata": { "owner": "analytics" } }),
            patch: json!({ "metadata": map_of(MAP_MAX_ENTRIES, "value") }),
            expect: json!({
                "name": "fully described",
                "metadata": map_of(MAP_MAX_ENTRIES, "value"),
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "type", "parameters"],
        },
        PatchCase {
            label: "sensitive parameters on a notebook the create left without any".to_string(),
            create: json!({ "name": "parameterised" }),
            patch: json!({ "parameters": { "warehouse": "dev", "rows": "100" } }),
            expect: json!({
                "name": "parameterised",
                "parameters": { "warehouse": "dev", "rows": "100" },
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "type", "metadata"],
        },
        PatchCase {
            label: "an environment configuration, which no create carries".to_string(),
            create: json!({ "name": "configured" }),
            // `EnvironmentConfig` is `imageVersion` plus a `PackageConfig` of
            // `packageManager` (required, and UV is `PackageManager`'s only member) and
            // `packageSpecification` (smithy_query shape="EnvironmentConfig",
            // shape="PackageManager").
            patch: json!({
                "environmentConfiguration": {
                    "imageVersion": "3.2",
                    "packageConfig": {
                        "packageManager": "UV",
                        "packageSpecification": "pandas==2.2.0",
                    },
                },
            }),
            expect: json!({
                "name": "configured",
                "environmentConfiguration": {
                    "imageVersion": "3.2",
                    "packageConfig": {
                        "packageManager": "UV",
                        "packageSpecification": "pandas==2.2.0",
                    },
                },
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "type", "metadata", "parameters"],
        },
        PatchCase {
            label: "every patchable member at once".to_string(),
            create: json!({
                "name": "all of it",
                "description": "the old text",
                "type": "DATA",
                "metadata": { "owner": "analytics" },
                "parameters": { "warehouse": "dev" },
            }),
            patch: json!({
                "name": "all of it, patched",
                "description": "the new text",
                "status": "ARCHIVED",
                "type": "SQL",
                "cellOrder": cells(2),
                "metadata": { "owner": "engineering", "tier": "gold" },
                "parameters": { "warehouse": "prod" },
                "environmentConfiguration": { "imageVersion": "4.0" },
            }),
            expect: json!({
                "name": "all of it, patched",
                "description": "the new text",
                "status": "ARCHIVED",
                "type": "SQL",
                "cellOrder": cells(2),
                "metadata": { "owner": "engineering", "tier": "gold" },
                "parameters": { "warehouse": "prod" },
                "environmentConfiguration": { "imageVersion": "4.0" },
            }),
            expect_absent: vec![],
        },
        PatchCase {
            label: "a patch carrying no patchable member at all".to_string(),
            create: json!({
                "name": "untouched",
                "description": "the only text",
                "type": "SQL",
                "metadata": { "owner": "analytics" },
            }),
            patch: json!({}),
            expect: json!({
                "name": "untouched",
                "description": "the only text",
                "type": "SQL",
                "metadata": { "owner": "analytics" },
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["parameters", "environmentConfiguration"],
        },
        PatchCase {
            label: "a patch carrying only a clientToken".to_string(),
            create: json!({ "name": "tokened", "description": "the only text" }),
            // `ClientToken` is 1..128 of `^[\x21-\x7E]+$` (smithy_query
            // shape="ClientToken").
            patch: json!({ "clientToken": "update-notebook-token-1" }),
            expect: json!({
                "name": "tokened",
                "description": "the only text",
                "status": NOTEBOOK_STATUS_ACTIVE,
                "cellOrder": [],
            }),
            expect_absent: vec!["type", "metadata", "parameters"],
        },
    ];
    // Every `NotebookStatus` member, so no member of that enum is left unpatched.
    for status in NOTEBOOK_STATUSES {
        cases.push(PatchCase {
            label: format!("a status patched to {status}"),
            create: json!({ "name": format!("{status} notebook") }),
            patch: json!({ "status": status }),
            expect: json!({
                "name": format!("{status} notebook"),
                "status": status,
                "cellOrder": [],
            }),
            expect_absent: vec!["description", "type", "metadata", "parameters"],
        });
    }
    cases
}

/// Create a domain that has settled to `AVAILABLE` plus one project in it: the
/// prerequisites every notebook needs.
async fn domain_with_project(dz: &Emulator, name: &str) -> (String, String) {
    let domain = dz.available_domain(name).await;
    let project = dz.project(&domain, &format!("{name} owner")).await;
    (domain, project)
}

/// Create one notebook from `body` and answer its id.
async fn create_notebook(dz: &Emulator, domain: &str, project: &str, body: &Value) -> String {
    let mut body = body.clone();
    body["owningProjectIdentifier"] = json!(project);
    let created = dz
        .call("POST", &format!("/v2/domains/{domain}/notebooks"), Some(body))
        .await;
    assert_eq!(
        created.status, 201,
        "creating the notebook to patch: expected 201, got {} {:?}",
        created.status, created.body
    );
    created.s("id")
}

/// Assert that `body` reports the record `case` expects, whichever operation answered it.
fn assert_record(case: &PatchCase, who: &str, body: &Value, domain: &str, project: &str, id: &str) {
    for (member, expected) in case
        .expect
        .as_object()
        .expect("every case expects an object of members")
    {
        assert_eq!(
            body.get(member),
            Some(expected),
            "case {:?}: {who} expected {member:?} {expected:?}, got {:?}",
            case.label,
            body.get(member)
        );
    }
    for member in &case.expect_absent {
        assert!(
            body.get(*member).is_none(),
            "case {:?}: {who} expected no {member:?}, got {:?}",
            case.label,
            body.get(*member)
        );
    }
    assert_eq!(
        (
            body.get("id").and_then(Value::as_str),
            body.get("domainId").and_then(Value::as_str),
            body.get("owningProjectId").and_then(Value::as_str),
        ),
        (Some(id), Some(domain), Some(project)),
        "case {:?}: {who} expected the patched notebook {id:?} of {domain:?}/{project:?}, got {body:?}",
        case.label
    );
}

/// RULES 1 and 3: the patch replaces what it carries, keeps what it omits, is persisted,
/// and records who changed the notebook and when.
#[tokio::test]
async fn a_patch_replaces_the_members_it_carries_and_persists_the_rest() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "patched-notebooks").await;

    for case in patch_cases() {
        let id = create_notebook(&dz, &domain, &project, &case.create).await;
        let uri = format!("/v2/domains/{domain}/notebooks/{id}");

        // What the create left behind, so the patch can be judged against it.
        let before = dz.call("GET", &uri, None).await;
        assert_eq!(
            before.status, 200,
            "case {:?}: reading the notebook before the patch expected 200, got {} {:?}",
            case.label, before.status, before.body
        );
        assert!(
            before.body.get("updatedAt").is_none() && before.body.get("updatedBy").is_none(),
            "case {:?}: a notebook nothing has updated expected no updatedAt/updatedBy, got {:?}",
            case.label,
            before.body
        );

        let patched = dz.call("PATCH", &uri, Some(case.patch.clone())).await;
        assert_eq!(
            patched.status, 200,
            "case {:?}: expected 200, got {} {:?}",
            case.label, patched.status, patched.body
        );
        assert_record(&case, "UpdateNotebook", &patched.body, &domain, &project, &id);

        // The patch is persisted: the next read reports the same record, which is what
        // tells a stored update apart from one computed only for this answer.
        let after = dz.call("GET", &uri, None).await;
        assert_eq!(
            after.status, 200,
            "case {:?}: reading the notebook back expected 200, got {} {:?}",
            case.label, after.status, after.body
        );
        assert_record(&case, "GetNotebook", &after.body, &domain, &project, &id);
        assert_eq!(
            after.body, patched.body,
            "case {:?}: the read expected the patched notebook {:?}, got {:?}",
            case.label, patched.body, after.body
        );

        // `createdBy`/`createdAt` belong to the create, so the patch leaves them alone.
        assert_eq!(
            (
                after.body.get("createdBy").cloned(),
                after.body.get("createdAt").cloned()
            ),
            (
                before.body.get("createdBy").cloned(),
                before.body.get("createdAt").cloned()
            ),
            "case {:?}: the patch expected createdBy/createdAt untouched, got {:?}",
            case.label,
            after.body
        );
        // The update is what sets `updatedBy`/`updatedAt` — the signing principal, and an
        // instant no earlier than the create's.
        assert_eq!(
            after.s("updatedBy"),
            CALLER,
            "case {:?}: expected the signing principal as updatedBy, got {:?}",
            case.label,
            after.s("updatedBy")
        );
        let created_at = before.body.get("createdAt").and_then(Value::as_f64);
        let updated_at = after.body.get("updatedAt").and_then(Value::as_f64);
        assert!(
            updated_at.is_some() && updated_at >= created_at,
            "case {:?}: expected an updatedAt no earlier than createdAt {created_at:?}, got {updated_at:?}",
            case.label
        );
    }
}

/// RULE 2: a collection member is REPLACED by what the patch carries, never merged into,
/// and a patch that carries an empty one empties the stored value.
///
/// The rows differ along which collection is patched and what the patch carries: entries
/// the stored map does not have, a subset of them, and the empty collection.
#[tokio::test]
async fn a_patched_collection_replaces_the_stored_one() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "replaced-collections").await;
    let id = create_notebook(
        &dz,
        &domain,
        &project,
        &json!({
            "name": "collections",
            "metadata": { "owner": "analytics", "team": "data" },
            "parameters": { "warehouse": "dev", "rows": "100" },
        }),
    )
    .await;
    let uri = format!("/v2/domains/{domain}/notebooks/{id}");

    // (label, patch, member, the value that member must then carry)
    let rows: Vec<(&str, Value, &str, Value)> = vec![
        (
            "cells where the create left none",
            json!({ "cellOrder": cells(4) }),
            "cellOrder",
            cells(4),
        ),
        (
            "fewer cells than are stored",
            json!({ "cellOrder": cells(1) }),
            "cellOrder",
            cells(1),
        ),
        (
            "an empty cell order, at `CellOrder`'s 0 minimum",
            json!({ "cellOrder": [] }),
            "cellOrder",
            json!([]),
        ),
        (
            "metadata holding an entry the stored map does not",
            json!({ "metadata": { "tier": "gold" } }),
            "metadata",
            json!({ "tier": "gold" }),
        ),
        (
            "an empty metadata map, which empties the stored one",
            json!({ "metadata": {} }),
            "metadata",
            json!({}),
        ),
        (
            "parameters holding one of the stored entries only",
            json!({ "parameters": { "warehouse": "dev" } }),
            "parameters",
            json!({ "warehouse": "dev" }),
        ),
        (
            "an empty parameters map, which empties the stored one",
            json!({ "parameters": {} }),
            "parameters",
            json!({}),
        ),
    ];
    for (label, patch, member, expected) in rows {
        let patched = dz.call("PATCH", &uri, Some(patch)).await;
        assert_eq!(
            patched.status, 200,
            "case {label:?}: expected 200, got {} {:?}",
            patched.status, patched.body
        );
        assert_eq!(
            patched.body.get(member),
            Some(&expected),
            "case {label:?}: expected {member:?} {expected:?}, got {:?}",
            patched.body.get(member)
        );
        let read = dz.call("GET", &uri, None).await;
        assert_eq!(
            read.body.get(member),
            Some(&expected),
            "case {label:?}: the read expected {member:?} {expected:?}, got {:?}",
            read.body.get(member)
        );
    }
}

/// RULE 1, over the modelled enums: every `NotebookStatus` and `NotebookType` member can
/// be patched onto a stored notebook, in any order, and each one is reported back.
#[tokio::test]
async fn every_modelled_status_and_type_member_can_be_patched_in_turn() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "enum-patched-notebooks").await;
    let id = create_notebook(&dz, &domain, &project, &json!({ "name": "the enum walk" })).await;
    let uri = format!("/v2/domains/{domain}/notebooks/{id}");

    // Each member in turn, then back to the one a create settles a notebook in, so a
    // status is shown to be reachable from any other and not only from `ACTIVE`.
    let statuses: Vec<&str> = NOTEBOOK_STATUSES
        .iter()
        .copied()
        .chain(std::iter::once(NOTEBOOK_STATUS_ACTIVE))
        .collect();
    for status in statuses {
        let patched = dz
            .call("PATCH", &uri, Some(json!({ "status": status })))
            .await;
        assert_eq!(
            (patched.status, patched.s("status").as_str()),
            (200, status),
            "case {status:?}: expected the notebook in {status}, got {} {:?}",
            patched.status,
            patched.body
        );
        let read = dz.call("GET", &uri, None).await;
        assert_eq!(
            read.s("status"),
            status,
            "case {status:?}: the read expected status {status:?}, got {:?}",
            read.body
        );
    }
    for notebook_type in NOTEBOOK_TYPES {
        let patched = dz
            .call("PATCH", &uri, Some(json!({ "type": notebook_type })))
            .await;
        assert_eq!(
            (patched.status, patched.s("type").as_str()),
            (200, *notebook_type),
            "case {notebook_type:?}: expected a {notebook_type} notebook, got {} {:?}",
            patched.status,
            patched.body
        );
        let read = dz.call("GET", &uri, None).await;
        assert_eq!(
            read.s("type"),
            *notebook_type,
            "case {notebook_type:?}: the read expected type {notebook_type:?}, got {:?}",
            read.body
        );
    }
}

/// RULE 4: the notebook must exist in the named domain, which must itself still be there,
/// and authorization — held ON a domain — decides the call before any lookup.
#[tokio::test]
async fn an_update_needs_the_notebook_to_exist_in_the_named_domain() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "missing-notebooks").await;
    let (other_domain, _) = domain_with_project(&dz, "missing-notebooks-other").await;
    let id = create_notebook(&dz, &domain, &project, &json!({ "name": "the only one" })).await;

    // (label, domain, notebook id, expected status, expected wire error code)
    let cases: Vec<(&str, String, String, u16, &str)> = vec![
        (
            "a notebook id nothing created",
            domain.clone(),
            "nosuchnotebook".to_string(),
            404,
            "ResourceNotFoundException",
        ),
        (
            "the right notebook id under the wrong domain",
            other_domain.clone(),
            id.clone(),
            404,
            "ResourceNotFoundException",
        ),
        (
            // A permission is held ON a domain, so the caller holds none on an identifier
            // the store serves no domain for: authorization decides the update first.
            "a well-formed domain id nothing created",
            "dzd_nosuchdomain000".to_string(),
            id.clone(),
            403,
            "AccessDeniedException",
        ),
        (
            // `DomainId` is `^dzd[-_][a-zA-Z0-9_-]{1,36}$` (smithy_query
            // shape="DomainId").
            "a malformed domain identifier",
            "not-a-domain".to_string(),
            id.clone(),
            400,
            "ValidationException",
        ),
        (
            // `NotebookId` is `^[a-zA-Z0-9_-]{1,36}$` (smithy_query shape="NotebookId").
            "a notebook identifier one character past the modelled 36 maximum",
            domain.clone(),
            "i".repeat(37),
            400,
            "ValidationException",
        ),
    ];
    for (label, domain_id, notebook_id, status, code) in cases {
        let answer = dz
            .call(
                "PATCH",
                &format!("/v2/domains/{domain_id}/notebooks/{notebook_id}"),
                Some(json!({ "name": "patched" })),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (status, code),
            "case {label:?}: expected {status} {code}, got {} {:?}",
            answer.status,
            answer.body
        );
    }

    // A notebook goes with its domain: once the domain is on its way out it holds no
    // notebook to patch.
    let deleted = dz.call("DELETE", &format!("/v2/domains/{domain}"), None).await;
    assert_eq!(
        deleted.status, 202,
        "deleting the domain expected 202, got {} {:?}",
        deleted.status, deleted.body
    );
    let gone = dz
        .call(
            "PATCH",
            &format!("/v2/domains/{domain}/notebooks/{id}"),
            Some(json!({ "name": "patched" })),
        )
        .await;
    assert_eq!(
        (gone.status, gone.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "a notebook whose domain is gone expected a 404 ResourceNotFoundException, got {} {:?}",
        gone.status,
        gone.body
    );
}

/// RULE 5: a patch outside the modelled constraints is refused with a 400
/// `ValidationException`, and writes nothing.
///
/// The rows differ along WHICH constraint the patch breaks: each string member one
/// character past its published maximum or below its minimum, a value outside each
/// modelled enum's member set, and each collection one entry past its published maximum.
#[tokio::test]
async fn a_patch_outside_the_modelled_constraints_is_refused() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "refused-notebook-patches").await;
    let create = json!({
        "name": "the stored one",
        "description": "the stored text",
        "type": "DATA",
    });
    let id = create_notebook(&dz, &domain, &project, &create).await;
    let uri = format!("/v2/domains/{domain}/notebooks/{id}");

    let cases: Vec<(String, Value)> = vec![
        (
            format!("a name one character past `NotebookName`'s {NAME_MAX_LEN} maximum"),
            json!({ "name": "n".repeat(NAME_MAX_LEN + 1) }),
        ),
        (
            "a name below `NotebookName`'s 1-character minimum".to_string(),
            json!({ "name": "" }),
        ),
        (
            format!(
                "a description one character past `Description`'s {DESCRIPTION_MAX_LEN} maximum"
            ),
            json!({ "description": "d".repeat(DESCRIPTION_MAX_LEN + 1) }),
        ),
        (
            // `NotebookStatus` is ACTIVE | ARCHIVED | SYNC_IN_PROGRESS | SYNC_FAILED, so
            // neither another resource's status nor the right member in the wrong case is
            // one of its values.
            "a status that is not a NotebookStatus member".to_string(),
            json!({ "status": "ENABLED" }),
        ),
        (
            "a NotebookStatus member in the wrong case".to_string(),
            json!({ "status": "active" }),
        ),
        (
            // `NotebookType` is DATA | SQL (smithy_query shape="NotebookType").
            "a type that is not a NotebookType member".to_string(),
            json!({ "type": "SPREADSHEET" }),
        ),
        (
            "a NotebookType member in the wrong case".to_string(),
            json!({ "type": "sql" }),
        ),
        (
            // `PackageManager` has the single member UV (smithy_query
            // shape="PackageManager"), so a package manager outside it is bad input even
            // though the member it sits under is a structure.
            "a package manager that is not a PackageManager member".to_string(),
            json!({
                "environmentConfiguration": {
                    "packageConfig": { "packageManager": "pip" },
                },
            }),
        ),
        (
            format!("a cell order one cell past `CellOrder`'s {CELL_ORDER_MAX_LEN} maximum"),
            json!({ "cellOrder": cells(CELL_ORDER_MAX_LEN + 1) }),
        ),
        (
            format!("metadata one entry past the modelled {MAP_MAX_ENTRIES} maximum"),
            json!({ "metadata": map_of(MAP_MAX_ENTRIES + 1, "value") }),
        ),
        (
            format!("parameters one entry past the modelled {MAP_MAX_ENTRIES} maximum"),
            json!({ "parameters": map_of(MAP_MAX_ENTRIES + 1, "value") }),
        ),
        (
            // `ClientToken` is 1..128 of `^[\x21-\x7E]+$` (smithy_query
            // shape="ClientToken").
            "a clientToken below the modelled 1-character minimum".to_string(),
            json!({ "clientToken": "" }),
        ),
    ];
    for (label, patch) in cases {
        let answer = dz.call("PATCH", &uri, Some(patch)).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, "ValidationException"),
            "case {label:?}: expected a 400 ValidationException, got {} {:?}",
            answer.status,
            answer.body
        );
        // Nothing was written: the stored notebook is still what the create left.
        let stored = dz.call("GET", &uri, None).await;
        assert_eq!(
            (
                stored.s("name"),
                stored.s("description"),
                stored.s("type"),
                stored.s("status")
            ),
            (
                "the stored one".to_string(),
                "the stored text".to_string(),
                "DATA".to_string(),
                NOTEBOOK_STATUS_ACTIVE.to_string()
            ),
            "case {label:?}: a refused patch expected to leave the stored notebook alone, got {:?}",
            stored.body
        );
        assert!(
            stored.body.get("updatedAt").is_none(),
            "case {label:?}: a refused patch expected no updatedAt, got {:?}",
            stored.body
        );
    }
}
