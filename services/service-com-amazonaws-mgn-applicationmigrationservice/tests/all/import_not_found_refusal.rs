// SPDX-License-Identifier: CC0-1.0

//! What `ListImportErrors` answers an `importID` the account holds no import under, and the
//! two forms a failure of this service names its error SHAPE in.
//!
//! RULE under test. An operation that ADDRESSES a resource of this service by its typed id
//! answers an id the account holds no such resource under with
//! `ResourceNotFoundException` — HTTP 404, the sentence naming the kind and the id
//! (`<Kind> with Id: '<id>' was not found`), `resourceId` the id the request asked for and
//! `resourceType` that kind — rather than with a refusal about the request being invalid: the
//! two are different answers to a client, one saying the resource does not exist (retrying
//! is pointless, and what was missing is named) and the other that the request could not be
//! acted on. The import a `ListImportErrors` call names is such a resource.
//!
//! RULE under test, second: a failure of this service names its error shape TWICE — the bare
//! shape NAME in the `x-amzn-errortype` header a restJson1 client resolves the shape from,
//! and the FULLY QUALIFIED shape id in the body's `__type`, under the namespace this
//! service's own front end declares its shapes in.
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::ops::types::S3BucketSource;
use service_com_amazonaws_mgn_applicationmigrationservice::state::{
    import_arn, ImportCounts, ImportRecord,
};

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, REGION};

/// The `resourceType` an import's not-found refusal names: the kind, as the API spells it.
const IMPORT_RESOURCE_TYPE: &str = "Import";

/// The namespace this service's wire names an error shape of its model under, in the body's
/// `__type` (see the crate's `service::wire`).
const WIRE_NAMESPACE: &str = "com.amazon.mgn";

/// The error shapes the rows below are answered with, by name.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const VALIDATION: &str = "ValidationException";
const UNINITIALIZED_ACCOUNT: &str = "UninitializedAccountException";

/// `importID`s in the modelled shape (`^import-[0-9a-zA-Z]{17}$`, length 24..24) that no
/// import of this test's account is recorded under — the class the rule generalises over:
/// the alphabet's digits, its lower and upper case letters, and a mixture of them.
const UNHELD_IMPORT_IDS: &[(&str, &str)] = &[
    ("all digits", "import-00000000000000000"),
    ("lower-case letters", "import-abcdefghijklmnopq"),
    ("upper-case letters", "import-ZZZZZZZZZZZZZZZZZ"),
    ("mixed case and digits", "import-A1b2C3d4E5f6G7h8I"),
];

/// The id an import is seeded under, likewise in the modelled shape.
const HELD_IMPORT_ID: &str = "import-held0000000000000";

/// An emulator holding ONE import of the served account, under [`HELD_IMPORT_ID`].
///
/// The import is put straight into the store, as if `StartImport` had placed it — the seam
/// every suite of this target seeds a precondition through — because what these rows are
/// about is which ids the LOOKUP resolves, not what an import places; the import flow itself
/// is driven end to end in `inventory_import`. The seeding is asserted against this
/// service's own listing below, so the row that is served names an import the service
/// reports.
fn emulator() -> Mgn {
    let emulator = Mgn::new();
    let now = SystemTime::now();
    let stored = emulator.store().lock().insert_import(ImportRecord {
        import_id: HELD_IMPORT_ID.to_string(),
        arn: import_arn(REGION, HELD_IMPORT_ID),
        account_id: EMULATOR_ACCOUNT.to_string(),
        s3_bucket_source: S3BucketSource {
            s3_bucket: "migration-inventory".to_string(),
            s3_key: "inventory/servers.csv".to_string(),
            s3_bucket_owner: None,
        },
        client_token: None,
        tags: BTreeMap::new(),
        started_at: now,
        // Settled already, so the listing reports the errors the import left behind rather
        // than the empty list a running import reports.
        settles_at: now - Duration::from_secs(1),
        counts: ImportCounts::default(),
        failures: Vec::new(),
        unplaceable: false,
    });
    assert!(
        stored,
        "seeding {HELD_IMPORT_ID:?} must store it (the store bound was not reached)"
    );
    emulator
}

/// The ids every row of the not-found table asks for: the unheld ones above, plus one that
/// differs from the import the account DOES hold by a single character — the nearest id to a
/// held one that still names no import.
fn unheld_ids() -> Vec<(String, String)> {
    let mut near_miss = HELD_IMPORT_ID.to_string();
    near_miss.pop();
    near_miss.push('9');
    let mut ids: Vec<(String, String)> = UNHELD_IMPORT_IDS
        .iter()
        .map(|(case, id)| ((*case).to_string(), (*id).to_string()))
        .collect();
    ids.push((
        "one character off the id the account holds".to_string(),
        near_miss,
    ));
    ids
}

/// `^import-[0-9a-zA-Z]{17}$` — the model's `ImportID` pattern (length 24..24), so a row
/// that asks for an id is asking for one the boundary serves to the handler rather than one
/// it refuses as malformed.
fn is_import_id(value: &str) -> bool {
    value.len() == 24
        && value.starts_with("import-")
        && value[7..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// RULE: a well-formed `importID` the account holds no import under is answered 404
/// `ResourceNotFoundException`, naming the kind and the id in its sentence and reporting them
/// in `resourceId` and `resourceType`; the id of an import the account DOES hold is served.
#[tokio::test]
async fn an_import_id_the_account_holds_nothing_under_is_not_found() {
    let emulator = emulator();

    // The import the account holds is one this service's own listing reports, so the served
    // row below names an existing resource rather than something only this suite believes in.
    let (status, listed) = emulator.call("ListImports", &json!({})).await;
    let held: Vec<&str> = listed["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|import| import["importID"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        (status, held.as_slice()),
        (200, [HELD_IMPORT_ID].as_slice()),
        "ListImports must report the one import the account holds, got {status} with {listed:?}"
    );

    for (case, import_id) in unheld_ids() {
        assert!(
            is_import_id(&import_id),
            "case {case:?}: the id a row asks for must be in the modelled ImportID shape, \
             got {import_id:?}"
        );
        let (status, error_type, body) = emulator
            .call_reporting_error_type("ListImportErrors", &json!({"importID": import_id}))
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (404, RESOURCE_NOT_FOUND),
            "case {case:?}: expected 404 {RESOURCE_NOT_FOUND}, got {status} with {body:?}"
        );
        assert_eq!(
            error_type.as_deref(),
            Some(RESOURCE_NOT_FOUND),
            "case {case:?}: expected x-amzn-errortype {RESOURCE_NOT_FOUND}, got {error_type:?}"
        );
        let expected_message = format!("Import with Id: '{import_id}' was not found");
        assert_eq!(
            body["message"].as_str(),
            Some(expected_message.as_str()),
            "case {case:?}: expected the sentence {expected_message:?}, got {:?}",
            body["message"]
        );
        assert_eq!(
            (body["resourceId"].as_str(), body["resourceType"].as_str()),
            (Some(import_id.as_str()), Some(IMPORT_RESOURCE_TYPE)),
            "case {case:?}: the refusal must report what was missing and which one, got \
             {body:?}"
        );
    }

    // The id the account DOES hold addresses a resource, so it is served rather than refused.
    let (status, served) = emulator
        .call("ListImportErrors", &json!({"importID": HELD_IMPORT_ID}))
        .await;
    assert_eq!(
        (status, served["items"].as_array().map(Vec::len)),
        (200, Some(0)),
        "case \"the id the account holds\": expected 200 with no errors, got {status} with \
         {served:?}"
    );
}

/// RULE: a failure of this service names its error shape as the bare shape NAME in the
/// `x-amzn-errortype` header and as the FULLY QUALIFIED shape id in the body's `__type`. The
/// rows differ along what the rule generalises over: which error shape the failure is, and
/// which status it is answered under.
#[tokio::test]
async fn a_failure_names_its_error_shape_in_both_forms() {
    // (case, whether the account is initialized, the request, the status, the error shape)
    let rows: Vec<(&str, bool, Value, u16, &str)> = vec![
        (
            "an importID naming no import",
            true,
            json!({"importID": UNHELD_IMPORT_IDS[0].1}),
            404,
            RESOURCE_NOT_FOUND,
        ),
        (
            "a nextToken this service never issued",
            true,
            json!({"importID": HELD_IMPORT_ID, "nextToken": "not-a-token-this-service-issued"}),
            400,
            VALIDATION,
        ),
        (
            "an account this service is not initialized in",
            false,
            json!({"importID": HELD_IMPORT_ID}),
            400,
            UNINITIALIZED_ACCOUNT,
        ),
    ];

    for (case, initialized, request, expected_status, shape) in rows {
        let emulator = emulator();
        if !initialized {
            emulator.withdraw_initialization();
        }
        let (status, error_type, body) = emulator
            .call_reporting_error_type("ListImportErrors", &request)
            .await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} with {body:?}"
        );
        assert_eq!(
            error_type.as_deref(),
            Some(shape),
            "case {case:?}: the header must name the bare shape {shape:?}, got {error_type:?}"
        );
        let qualified = format!("{WIRE_NAMESPACE}#{shape}");
        assert_eq!(
            body["__type"].as_str(),
            Some(qualified.as_str()),
            "case {case:?}: the body must name {qualified:?}, got {body:?}"
        );
    }
}
