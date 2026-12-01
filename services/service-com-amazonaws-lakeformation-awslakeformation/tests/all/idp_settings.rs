// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for a Data Catalog's IdP settings: the one member of its data lake
//! settings a write does not REPLACE.
//!
//! "If you omit `IdpSettings` from a `PutDataLakeSettings` request, Lake Formation
//! preserves your stored IdP settings" (`DataLakeSettings$IdpSettings`), and within the
//! structure "you can update the fields independently with `PutDataLakeSettings`. If you
//! omit a field, Lake Formation preserves its stored value" — so each field is replaced only
//! by a write that names it, an empty `Scope` clears the scope, and a catalog nothing has
//! written them for reads back no `IdpSettings` at all.
//!
//! Every call goes over the wire the way an SDK client does — a `restJson1` `POST` of a
//! JSON body through the router that claims `lakeformation`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::glue_catalog::{
    account_catalog, emulator, error_code, invalid_arn_message, lake_formation as call,
};

/// A `DataLakePrincipal` naming `identifier`.
fn principal(identifier: &str) -> Value {
    json!({ "DataLakePrincipalIdentifier": identifier })
}

/// `PutDataLakeSettings` of `settings` for the account's own catalog.
async fn put_settings(router: &MultiServiceRouter, settings: &Value) -> (u16, Value) {
    call(
        router,
        "PutDataLakeSettings",
        &json!({ "DataLakeSettings": settings }),
    )
    .await
}

/// The `DataLakeSettings` of the account's own catalog, asserting the read answered 200.
async fn get_settings(router: &MultiServiceRouter, case: &str) -> Value {
    let (status, payload) = call(router, "GetDataLakeSettings", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetDataLakeSettings 200, got {status} {payload:?}"
    );
    payload
        .get("DataLakeSettings")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a DataLakeSettings, got {payload:?}"))
}

/// The `IdpSettings` a read answers, or `None` when it omits the member.
async fn get_idp_settings(router: &MultiServiceRouter, case: &str) -> Option<Value> {
    get_settings(router, case).await.get("IdpSettings").cloned()
}

#[tokio::test]
async fn a_catalog_nothing_has_written_idp_settings_for_omits_the_member() {
    // "If you have not stored IdP settings, GetDataLakeSettings omits IdpSettings."
    // The rows differ along what ELSE has been written for the catalog, since a write that
    // names no IdP settings stores none.
    let cases: Vec<(&str, Option<Value>)> = vec![
        ("before any write", None),
        ("a write that names another member", Some(json!({ "TrustedResourceOwners": [] }))),
        ("a write that names nothing at all", Some(json!({}))),
    ];

    for (case, settings) in &cases {
        let router = emulator();
        if let Some(settings) = settings {
            let (status, payload) = put_settings(&router, settings).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected PutDataLakeSettings 200, got {status} {payload:?}"
            );
        }
        let read = get_idp_settings(&router, case).await;
        assert_eq!(
            read, None,
            "case {case:?}: expected no IdpSettings, got {read:?}"
        );
    }
}

#[tokio::test]
async fn idp_settings_read_back_as_written() {
    // RULE: a write that names `IdpSettings` stores exactly the fields it names, whatever
    // scope entry form and flag value they carry. Rows differ along what the rule
    // generalises over: which identifier form each scope entry uses, how many entries the
    // scope carries, both values the flag admits, and each field named on its own.
    let organization = "arn:aws:organizations::111122223333:organization/o-exampleorgid";
    let organizational_unit = concat!(
        "arn:aws:organizations::111122223333:ou/o-exampleorgid/",
        "ou-examplerootid111-exampleouid111"
    );
    let cases: Vec<(&str, Value)> = vec![
        (
            "an account id in the scope",
            json!({ "Scope": [principal("210987654321")] }),
        ),
        (
            "an organization and an organizational unit",
            json!({
                "Scope": [principal(organization), principal(organizational_unit)],
                "UseIAMRoleGrants": true,
            }),
        ),
        (
            "every supported entry form with the flag off",
            json!({
                "Scope": [
                    principal(&account_catalog()),
                    principal(organization),
                    principal(organizational_unit),
                ],
                "UseIAMRoleGrants": false,
            }),
        ),
        (
            "the flag alone",
            json!({ "UseIAMRoleGrants": false }),
        ),
        (
            "an empty scope",
            json!({ "Scope": [] }),
        ),
    ];

    for (case, idp_settings) in &cases {
        let router = emulator();
        let (status, payload) = put_settings(&router, &json!({ "IdpSettings": idp_settings })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutDataLakeSettings 200, got {status} {payload:?}"
        );
        let read = get_idp_settings(&router, case).await;
        assert_eq!(
            read.as_ref(),
            Some(idp_settings),
            "case {case:?}: expected {idp_settings:?}, got {read:?}"
        );
    }
}

#[tokio::test]
async fn a_later_write_preserves_every_idp_field_it_does_not_name() {
    // RULE: the IdP settings are MERGED onto what is stored while everything around them is
    // replaced — "if you omit IdpSettings … Lake Formation preserves your stored IdP
    // settings", and "if you omit a field, Lake Formation preserves its stored value", with
    // an empty list the way to CLEAR the scope.
    //
    // The steps walk one catalog through writes that name the structure, one field of it,
    // the other field, an empty scope, and none of it — each with the read that shows what
    // survived.
    let stored = json!({
        "Scope": [principal("210987654321")],
        "UseIAMRoleGrants": false,
    });
    let steps: Vec<(&str, Value, Option<Value>)> = vec![
        (
            "the first write stores both fields",
            json!({ "IdpSettings": stored }),
            Some(json!({
                "Scope": [principal("210987654321")],
                "UseIAMRoleGrants": false,
            })),
        ),
        (
            "a write that names no IdP settings preserves both",
            json!({ "DataLakeAdmins": [] }),
            Some(json!({
                "Scope": [principal("210987654321")],
                "UseIAMRoleGrants": false,
            })),
        ),
        (
            "a write that names the structure and no field preserves both",
            json!({ "IdpSettings": {} }),
            Some(json!({
                "Scope": [principal("210987654321")],
                "UseIAMRoleGrants": false,
            })),
        ),
        (
            "a write that names only the flag replaces it and keeps the scope",
            json!({ "IdpSettings": { "UseIAMRoleGrants": true } }),
            Some(json!({
                "Scope": [principal("210987654321")],
                "UseIAMRoleGrants": true,
            })),
        ),
        (
            "a write that names only the scope replaces it and keeps the flag",
            json!({ "IdpSettings": { "Scope": [principal("444455556666")] } }),
            Some(json!({
                "Scope": [principal("444455556666")],
                "UseIAMRoleGrants": true,
            })),
        ),
        (
            "an empty scope clears the scope and keeps the flag",
            json!({ "IdpSettings": { "Scope": [] } }),
            Some(json!({ "Scope": [], "UseIAMRoleGrants": true })),
        ),
    ];

    let router = emulator();
    for (case, settings, expected) in &steps {
        let (status, payload) = put_settings(&router, settings).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutDataLakeSettings 200, got {status} {payload:?}"
        );
        let read = get_idp_settings(&router, case).await;
        assert_eq!(
            read.as_ref(),
            expected.as_ref(),
            "case {case:?}: expected {expected:?}, got {read:?}"
        );

        // The write replaced everything AROUND the IdP settings: the member the previous
        // step named is gone unless this one named it too.
        let whole = get_settings(&router, case).await;
        for member in ["DataLakeAdmins", "TrustedResourceOwners"] {
            let named = settings.get(member).is_some();
            assert_eq!(
                whole.get(member).is_some(),
                named,
                "case {case:?}: expected {member} to be present only when the write named it, \
                 got {whole:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_scope_entry_that_identifies_nothing_is_refused_and_changes_nothing() {
    // RULE: "each DataLakePrincipalIdentifier must contain one of the following: An Amazon
    // Web Services account ID …; An organization ARN …; An organizational unit (OU) ARN",
    // so an identifier that is neither an account id nor an ARN names none of them and is
    // refused with the service's ARN-shape sentence, leaving the stored settings alone.
    //
    // Rows differ along how the entry fails to identify anything, and where in the list it
    // sits.
    let cases: Vec<(&str, Value, String)> = vec![
        (
            "an organization id without the ARN around it",
            json!({ "Scope": [principal("o-exampleorgid")] }),
            invalid_arn_message("o-exampleorgid"),
        ),
        (
            "an account name",
            json!({ "Scope": [principal("my-account")] }),
            invalid_arn_message("my-account"),
        ),
        (
            "an account id one digit short",
            json!({ "Scope": [principal("12345678901")] }),
            invalid_arn_message("12345678901"),
        ),
        (
            "an entry naming no identifier at all",
            json!({ "Scope": [json!({})] }),
            invalid_arn_message(""),
        ),
        (
            "a bad entry after a good one",
            json!({
                "Scope": [principal("210987654321"), principal("not-an-account")],
                "UseIAMRoleGrants": false,
            }),
            invalid_arn_message("not-an-account"),
        ),
    ];

    for (case, idp_settings, message) in &cases {
        let router = emulator();
        // Settings the refused write must leave exactly as they are.
        let first = json!({ "IdpSettings": { "UseIAMRoleGrants": true } });
        let (status, payload) = put_settings(&router, &first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first PutDataLakeSettings 200, got {status} {payload:?}"
        );

        let (status, payload) = put_settings(&router, &json!({ "IdpSettings": idp_settings })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected PutDataLakeSettings 400, got {status} {payload:?}"
        );
        assert_eq!(
            error_code(&payload),
            "InvalidInputException",
            "case {case:?}: expected InvalidInputException, got {payload:?}"
        );
        assert_eq!(
            payload.get("Message").and_then(Value::as_str),
            Some(message.as_str()),
            "case {case:?}: expected the message {message:?}, got {payload:?}"
        );

        let read = get_idp_settings(&router, case).await;
        assert_eq!(
            read,
            Some(json!({ "UseIAMRoleGrants": true })),
            "case {case:?}: expected the refused write to change nothing, got {read:?}"
        );
    }
}
