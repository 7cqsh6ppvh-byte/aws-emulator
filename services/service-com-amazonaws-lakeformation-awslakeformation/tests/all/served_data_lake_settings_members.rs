// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for the three members a served `DataLakeSettings` body carries that this
//! checkout's Smithy model declares nowhere.
//!
//! Every call goes over the wire the way an SDK client does — a `restJson1` `POST` of a JSON
//! body through the router that claims `lakeformation` — so what a read answers can only be
//! what the service wrote out of the single shared engine store.
//!
//! RULE: a `GetDataLakeSettings` 200 carries, beside the ten members
//! `com.amazonaws.lakeformation#DataLakeSettings` declares, three more on every settings
//! structure it answers, each DERIVED from the settings stored for the addressed catalog:
//!
//! * `DisallowGrantOnIAMAllowedPrincipals` — the complement of the create-time default grant
//!   to the group that stands for every principal IAM itself allows: `false` while either
//!   create-default member holds that grant, `true` once neither does;
//! * `SetSourceIdentity` — whether `Parameters` carries the documented `SET_SOURCE_IDENTITY`
//!   key with the value that turns the setting on ("Accepted values are `TRUE` and `FALSE` …
//!   Default is \"FALSE\"", `smithy_query(query="doc",shape="DataLakeSettings",
//!   member="Parameters")`), whatever case it is spelled in;
//! * `WhitelistedForExternalDataFiltering` — the accounts the modelled
//!   `ExternalDataFilteringAllowList` allows to perform external data filtering, and the
//!   empty list for settings naming none.
//!
//! Each is present on EVERY such answer, for every catalog and in every settings state, so a
//! client that reads one of those names finds a value rather than a missing key.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::glue_catalog::{account_catalog, emulator, lake_formation as call, lake_formation_wire};

/// The three members the served wire carries beside the modelled ones.
///
/// Named here, with the suite that owns the rule, so the sibling settings suite checks their
/// presence without spelling them a second time.
pub const SERVED_MEMBERS: [&str; 3] = [
    "DisallowGrantOnIAMAllowedPrincipals",
    "SetSourceIdentity",
    "WhitelistedForExternalDataFiltering",
];

/// The group a create-time default grant names, spelled as Lake Formation spells it on the
/// wire.
const IAM_ALLOWED_PRINCIPALS: &str = "IAM_ALLOWED_PRINCIPALS";

/// The create-default value that selects access control by IAM permissions: the single entry
/// `DataLakeSettings$CreateDatabaseDefaultPermissions` admits beside the empty array.
fn iam_access_control_default() -> Value {
    json!([{
        "Principal": { "DataLakePrincipalIdentifier": IAM_ALLOWED_PRINCIPALS },
        "Permissions": ["ALL"],
    }])
}

/// A `DataLakePrincipal` naming `identifier`.
fn principal(identifier: &str) -> Value {
    json!({ "DataLakePrincipalIdentifier": identifier })
}

/// The whole `DataLakeSettings` of a read, asserting 200 and that the member is there.
async fn read_settings(router: &MultiServiceRouter, case: &str, catalog_id: Option<&str>) -> Value {
    let mut body = json!({});
    if let Some(catalog_id) = catalog_id {
        body["CatalogId"] = json!(catalog_id);
    }
    let (status, payload) = call(router, "GetDataLakeSettings", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetDataLakeSettings 200, got {status} {payload:?}"
    );
    payload
        .get("DataLakeSettings")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a DataLakeSettings, got {payload:?}"))
}

/// Write `settings` for `catalog_id`, asserting the service stored them.
async fn write_settings(
    router: &MultiServiceRouter,
    case: &str,
    catalog_id: Option<&str>,
    settings: &Value,
) {
    let mut body = json!({ "DataLakeSettings": settings });
    if let Some(catalog_id) = catalog_id {
        body["CatalogId"] = json!(catalog_id);
    }
    let (status, payload) = call(router, "PutDataLakeSettings", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutDataLakeSettings 200, got {status} {payload:?}"
    );
}

/// One row of the table below: the case, the settings a write persists first (`None` writes
/// nothing at all), and what the three served members must then report.
type Row = (&'static str, Option<Value>, bool, bool, Value);

/// The settings states the rule is read over: the rows differ along which create-defaults
/// hold the IAM-allowed-principals grant, what the source-identity parameter carries and how
/// it is spelled, and how many accounts the allow list names.
fn rows() -> Vec<Row> {
    vec![
        (
            // The state a Data Catalog nothing has configured is under: the create-time
            // default grant in place, no parameter set, no account allowed to filter.
            "a catalog nothing has configured",
            None,
            false,
            false,
            json!([]),
        ),
        (
            "every member written, with an allowed account and the setting on",
            Some(json!({
                "DataLakeAdmins": [principal(&format!(
                    "arn:aws:iam::{}:role/lake-admin",
                    account_catalog()
                ))],
                "CreateDatabaseDefaultPermissions": iam_access_control_default(),
                "CreateTableDefaultPermissions": iam_access_control_default(),
                "Parameters": { "CROSS_ACCOUNT_VERSION": "5", "SET_SOURCE_IDENTITY": "TRUE" },
                "ExternalDataFilteringAllowList": [principal("111122223333")],
            })),
            false,
            true,
            json!([principal("111122223333")]),
        ),
        (
            "Lake Formation permissions only, with the setting off",
            Some(json!({
                "CreateDatabaseDefaultPermissions": [],
                "CreateTableDefaultPermissions": [],
                "Parameters": { "SET_SOURCE_IDENTITY": "FALSE" },
            })),
            true,
            false,
            json!([]),
        ),
        (
            "the setting on, spelled in lower case",
            Some(json!({ "Parameters": { "SET_SOURCE_IDENTITY": "true" } })),
            true,
            true,
            json!([]),
        ),
        (
            "the table create-default alone under IAM access control",
            Some(json!({ "CreateTableDefaultPermissions": iam_access_control_default() })),
            false,
            false,
            json!([]),
        ),
        (
            "two accounts allowed to filter",
            Some(json!({
                "ExternalDataFilteringAllowList": [
                    principal("111122223333"),
                    principal("210987654321"),
                ],
                "AllowExternalDataFiltering": true,
            })),
            true,
            false,
            json!([principal("111122223333"), principal("210987654321")]),
        ),
        (
            "a structure carrying nothing at all",
            Some(json!({})),
            true,
            false,
            json!([]),
        ),
    ]
}

#[tokio::test]
async fn a_settings_read_reports_the_served_members_out_of_the_stored_settings() {
    for (case, settings, disallowed, source_identity, allowed) in rows() {
        // A fresh emulator per row, so the read can only be about this row's own write.
        let router = emulator();
        if let Some(settings) = &settings {
            write_settings(&router, case, None, settings).await;
        }

        let read = read_settings(&router, case, None).await;
        assert_eq!(
            read[SERVED_MEMBERS[0]].as_bool(),
            Some(disallowed),
            "case {case:?}: expected {} = {disallowed}, got {read}",
            SERVED_MEMBERS[0]
        );
        assert_eq!(
            read[SERVED_MEMBERS[1]].as_bool(),
            Some(source_identity),
            "case {case:?}: expected {} = {source_identity}, got {read}",
            SERVED_MEMBERS[1]
        );
        assert_eq!(
            read[SERVED_MEMBERS[2]], allowed,
            "case {case:?}: expected {} = {allowed}, got {read}",
            SERVED_MEMBERS[2]
        );

        // A report must not change what a later caller sees: two more reads answer the same
        // settings, served members included.
        for again in 2..=3 {
            let repeated = read_settings(&router, case, None).await;
            assert_eq!(
                repeated, read,
                "case {case:?} read {again}: a report must not change state — expected \
                 {read}, got {repeated}"
            );
        }
    }
}

#[tokio::test]
async fn the_served_allow_list_carries_the_modelled_one() {
    // INVARIANT: the two names report one list, whatever the settings hold — the modelled
    // member when it is there, the empty list when it is not. The same rows, so every
    // settings state is read through it.
    for (case, settings, _, _, _) in rows() {
        let router = emulator();
        if let Some(settings) = &settings {
            write_settings(&router, case, None, settings).await;
        }

        let read = read_settings(&router, case, None).await;
        let modelled = read
            .get("ExternalDataFilteringAllowList")
            .cloned()
            .unwrap_or_else(|| json!([]));
        assert_eq!(
            read[SERVED_MEMBERS[2]], modelled,
            "case {case:?}: the two names must report one list, got {read}"
        );
    }
}

#[tokio::test]
async fn every_catalog_a_read_addresses_carries_the_served_members() {
    // The members belong to the settings structure rather than to one catalog: the rows
    // differ along which Data Catalog the read addresses — none at all ("The identifier for
    // the Data Catalog. By default, the account ID."), the account's own id spelled out,
    // another account's id, and a catalog id that is not an account id at all.
    let account = account_catalog();
    let cases: Vec<(&str, Option<&str>)> = vec![
        ("no CatalogId at all", None),
        ("the account's own id", Some(account.as_str())),
        ("another account's id", Some("210987654321")),
        ("a federated catalog name", Some("spark_catalog")),
    ];

    let router = emulator();
    for (case, catalog_id) in cases {
        let read = read_settings(&router, case, catalog_id).await;
        for served in SERVED_MEMBERS {
            assert!(
                read.get(served).is_some(),
                "case {case:?}: expected the served member {served:?}, got {read}"
            );
        }
    }
}

#[tokio::test]
async fn the_served_members_are_keys_of_the_settings_on_the_wire() {
    // Read before anything is folded into the body: the three members are keys of
    // `$.DataLakeSettings` itself, beside the modelled ones, and no modelled member is lost.
    let router = emulator();
    let written = json!({
        "CreateDatabaseDefaultPermissions": [],
        "CreateTableDefaultPermissions": [],
        "Parameters": { "SET_SOURCE_IDENTITY": "TRUE" },
        "ExternalDataFilteringAllowList": [principal("111122223333")],
        "TrustedResourceOwners": ["210987654321"],
    });
    write_settings(&router, "a configured catalog", None, &written).await;

    let (status, _error_type, raw) =
        lake_formation_wire(&router, "GetDataLakeSettings", &json!({})).await;
    assert_eq!(
        status,
        200,
        "expected GetDataLakeSettings 200, got {status} {:?}",
        String::from_utf8_lossy(&raw)
    );
    let document: Value = serde_json::from_slice(&raw).expect("the body is JSON");
    let settings = document
        .get("DataLakeSettings")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("expected a DataLakeSettings object, got {document}"));
    for served in SERVED_MEMBERS {
        assert!(
            settings.contains_key(served),
            "expected {served:?} among the keys the wire carries, got {document}"
        );
    }
    for (member, value) in written.as_object().expect("the written settings") {
        assert_eq!(
            settings.get(member),
            Some(value),
            "expected the modelled member {member:?} to be unchanged, got {document}"
        );
    }
}
