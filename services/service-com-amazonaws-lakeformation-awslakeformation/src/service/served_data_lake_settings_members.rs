// SPDX-License-Identifier: CC0-1.0

//! The three members a served `DataLakeSettings` body carries that this checkout's Smithy
//! model declares nowhere.
//!
//! # The gap this closes
//!
//! The model a service crate is generated from is a SNAPSHOT of the API, and the served wire
//! carries more of a Data Catalog's settings than it declares. `DataLakeSettings` declares ten
//! members and no `@jsonName` on any of them
//! (`smithy_query(query="shape",shape="DataLakeSettings",
//! model_path="services/service-com-amazonaws-lakeformation-awslakeformation/smithy-model/com-amazonaws-lakeformation-awslakeformation.json")`),
//! while a settings READ answers three more beside them — the legacy names of the same three
//! settings the modelled members already carry:
//!
//! * whether granting on the group that stands for "every principal IAM itself allows" is
//!   disallowed for this catalog, which is the complement of the create-time default grant to
//!   that group the two create-default members hold
//!   ([`crate::state::IAM_ALLOWED_PRINCIPALS`]);
//! * whether the source-identity setting is on, which `Parameters` carries under
//!   [`crate::state::SET_SOURCE_IDENTITY_PARAMETER`] ("Accepted values are `TRUE` and `FALSE`
//!   … Default is \"FALSE\"", `smithy_query(query="doc",shape="DataLakeSettings",
//!   member="Parameters")`);
//! * the accounts allowed to perform external data filtering, which the modelled
//!   `ExternalDataFilteringAllowList` holds.
//!
//! Each is ALWAYS on the wire, so a client that reads one of those names — a console or an
//! SDK path still bound to the legacy spelling, or code that round-trips a read back into a
//! write — finds a value rather than a missing key, and a reader that treats a missing key as
//! "the setting is unknown" takes the same branch it takes against the real service.
//!
//! # Where the values come from
//!
//! Nothing here invents one. Each is DERIVED from the modelled members of the very body the
//! framework renderer just wrote out of the settings the handler read for the addressed
//! catalog ([`crate::ops::get_data_lake_settings`]), so the legacy name and the modelled one
//! can never report two different answers, for any catalog and in any settings state —
//! including the state a catalog nothing has configured is under
//! ([`crate::state::default_data_lake_settings`]), where the create-time default grant is in
//! place, no parameter is set and no account is allowed to filter.
//!
//! # Why it is written here
//!
//! A member the model declares nowhere cannot be a field of a generated shape
//! (`smithy_macros::smithy` refuses a field no Smithy member backs), so neither a handler nor
//! the schema serializer in this crate can write it. It is written over the rendered body
//! instead, at the one seam this service owns over every answer it writes
//! ([`super::rest_json_error_body::LakeFormationRestJson`]), beside the rule that owns what a
//! FAILURE body carries.
//!
//! The rewrite ITSELF is not this module's: the body is read and written back value by value
//! through the shared plumbing every service whose wire carries an unmodelled member uses
//! ([`::service_common::success_body_members`]), so every VALUE the renderer wrote is written
//! back byte for byte and a response this rule owns nothing about — a failure, a streamed
//! body, another operation's answer — is left exactly as the renderer wrote it. What the
//! rewrite does not preserve is the ORDER of the members of each object it rewrites, which
//! carries no meaning on this protocol.
//!
//! REMOVE this rewrite when the model is refreshed to a snapshot that declares the three
//! members: they are then fields of `DataLakeSettings` like any other, and
//! `tests/all/served_data_lake_settings_members.rs` pins the wire form either way. The first
//! derivation to revisit then is the grant flag's: the other two members name a setting the
//! model documents, while that one is read off the create-time default grant because the
//! group those members grant to is what "granting on IAM-allowed principals" is about.

use ::aws_smithy_runtime_api::http::Response as RtResponse;
use ::serde_json::value::RawValue;
use ::serde_json::Value;
use ::service_common::success_body_members::{raw_value, with_rewritten_success_body, RawObject};

/// The operation whose success body carries a `DataLakeSettings`: the settings read
/// (`smithy_query(query="operation",operation="GetDataLakeSettings")` reports the single
/// output member `DataLakeSettings`).
///
/// The settings WRITE answers an empty body — `PutDataLakeSettingsResponse` declares no
/// member — so there is no settings structure on its wire to report these members on.
const GET_DATA_LAKE_SETTINGS: &str = "GetDataLakeSettings";

/// The member the read answers the settings under.
const DATA_LAKE_SETTINGS: &str = "DataLakeSettings";

/// The served member reporting whether granting on the IAM-allowed-principals group is
/// disallowed for this catalog.
const DISALLOW_GRANT_ON_IAM_ALLOWED_PRINCIPALS: &str = "DisallowGrantOnIAMAllowedPrincipals";

/// The served member reporting whether the source-identity setting is on.
const SET_SOURCE_IDENTITY: &str = "SetSourceIdentity";

/// The served member listing the accounts allowed to perform external data filtering.
const WHITELISTED_FOR_EXTERNAL_DATA_FILTERING: &str = "WhitelistedForExternalDataFiltering";

/// The three members together, for the check that leaves a body already carrying any of them
/// alone.
const SERVED_MEMBERS: [&str; 3] = [
    DISALLOW_GRANT_ON_IAM_ALLOWED_PRINCIPALS,
    SET_SOURCE_IDENTITY,
    WHITELISTED_FOR_EXTERNAL_DATA_FILTERING,
];

/// The modelled map the source-identity setting is carried in
/// (`DataLakeSettings$Parameters`).
const PARAMETERS: &str = "Parameters";

/// The modelled member holding the accounts allowed to perform external data filtering
/// (`DataLakeSettings$ExternalDataFilteringAllowList`).
const EXTERNAL_DATA_FILTERING_ALLOW_LIST: &str = "ExternalDataFilteringAllowList";

/// The two modelled members that hold a catalog's create-time default grants
/// (`DataLakeSettings$CreateDatabaseDefaultPermissions` and
/// `$CreateTableDefaultPermissions`), each admitting "an empty array or an array that
/// contains a single JSON object that grants ALL to IAM_ALLOWED_PRINCIPALS"
/// (`smithy_query(query="doc",shape="DataLakeSettings",
/// member="CreateDatabaseDefaultPermissions")`).
const CREATE_DEFAULT_MEMBERS: [&str; 2] = [
    "CreateDatabaseDefaultPermissions",
    "CreateTableDefaultPermissions",
];

/// The member of one create-default entry naming who it grants to
/// (`PrincipalPermissions$Principal`).
const PRINCIPAL: &str = "Principal";

/// The member of a principal carrying its identifier
/// (`DataLakePrincipal$DataLakePrincipalIdentifier`).
const DATA_LAKE_PRINCIPAL_IDENTIFIER: &str = "DataLakePrincipalIdentifier";

/// What the allow-list member reports for settings that name no account at all: the empty
/// list, which is a value a client reads rather than a missing key.
const NO_PRINCIPALS: &str = "[]";

/// One boolean as its own JSON bytes.
fn flag(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// Whether `settings` still leave the create-time default grant to the IAM-allowed-principals
/// group in place: whether either create-default member holds an entry granting to that
/// group.
///
/// That group is the one principal those two members admit beside the empty list, and a
/// catalog under it is the one whose access control is IAM's — "A value that assigns ALL to
/// IAM_ALLOWED_PRINCIPALS indicates access control by IAM permissions" — so while it holds
/// that grant the group is still granted on, and once neither member holds it the catalog
/// grants it nothing.
///
/// The entry is recognised by the principal it grants to. The typed predicate on the write
/// side also requires the single permission that selects that setting
/// ([`crate::state::validate_data_lake_settings`] admits no other entry on either member), so
/// the two readings cannot disagree about a structure this service stored; this seam reads
/// JSON and cannot call that predicate.
///
/// The two members are read TOGETHER, because one flag reports the catalog: while either of
/// them still hands that group its default grant, the group is granted on at this catalog.
fn grants_the_iam_allowed_principals_default(settings: &RawObject) -> bool {
    CREATE_DEFAULT_MEMBERS.iter().any(|member| {
        // Absent: the model gives this member's absence its own meaning, and a catalog whose
        // create-default names nothing hands that group no default grant.
        let Some(entries) = settings.get(*member) else {
            return false;
        };
        match ::serde_json::from_str::<Vec<Value>>(entries.get()) {
            Ok(entries) => entries.iter().any(|entry| {
                entry
                    .get(PRINCIPAL)
                    .and_then(|principal| principal.get(DATA_LAKE_PRINCIPAL_IDENTIFIER))
                    .and_then(Value::as_str)
                    == Some(crate::state::IAM_ALLOWED_PRINCIPALS)
            }),
            // Present but in a form this reading cannot follow: it says nothing about the
            // grant, so the member is read as still holding it rather than as having dropped
            // it — a catalog whose access control is IAM's must not be reported as one that
            // grants that group nothing.
            Err(_) => true,
        }
    })
}

/// Whether the source-identity setting is on for `settings`: whether the documented
/// `Parameters` key carries the value that turns it on. The comparison folds case, exactly as
/// the write that stored it does — the documented value spelled in another case is stored
/// rather than refused ([`crate::state::validate_data_lake_settings`]).
fn sets_source_identity(settings: &RawObject) -> bool {
    let Some(parameters) = settings.get(PARAMETERS) else {
        return false;
    };
    let Ok(parameters) = ::serde_json::from_str::<Value>(parameters.get()) else {
        return false;
    };
    parameters
        .get(crate::state::SET_SOURCE_IDENTITY_PARAMETER)
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case(crate::state::PARAMETER_TRUE))
}

/// The settings structure `settings` as this service sends it — the three served members
/// beside the modelled ones — or `None` when this rule owns nothing about it: a value that is
/// not a JSON object, or one already carrying all three.
fn served_settings(settings: &RawValue) -> Option<Vec<u8>> {
    let mut object: RawObject = ::serde_json::from_str(settings.get()).ok()?;
    if SERVED_MEMBERS
        .iter()
        .all(|member| object.contains_key(*member))
    {
        return None;
    }
    let disallowed = !grants_the_iam_allowed_principals_default(&object);
    let source_identity = sets_source_identity(&object);
    // The accounts allowed to filter are the modelled member's own bytes, so the two names
    // carry one list; settings naming none report the empty list.
    let listed = match object.get(EXTERNAL_DATA_FILTERING_ALLOW_LIST).copied() {
        Some(listed) => listed,
        None => raw_value(NO_PRINCIPALS.as_bytes())?,
    };
    // Each member is added only where the body does not carry it already, so a model
    // refreshed to declare ONE of the three keeps the renderer's own value for that one and
    // the other two are still reported.
    for (member, value) in [
        (
            DISALLOW_GRANT_ON_IAM_ALLOWED_PRINCIPALS,
            raw_value(flag(disallowed).as_bytes())?,
        ),
        (
            SET_SOURCE_IDENTITY,
            raw_value(flag(source_identity).as_bytes())?,
        ),
        (WHITELISTED_FOR_EXTERNAL_DATA_FILTERING, listed),
    ] {
        object.entry(member.to_string()).or_insert(value);
    }
    ::serde_json::to_vec(&object).ok()
}

/// `body` as this service sends it for `operation` — the served members on the settings the
/// body carries — or `None` when this rule owns nothing about it: another operation's body, a
/// body carrying no settings, or one already carrying them.
#[must_use]
pub fn served_success_body(operation: &str, body: &[u8]) -> Option<Vec<u8>> {
    if operation != GET_DATA_LAKE_SETTINGS {
        return None;
    }
    // The settings' own rewritten bytes, taken first so they outlive the body object that
    // carries them.
    let served = {
        let object: RawObject = ::serde_json::from_slice(body).ok()?;
        served_settings(object.get(DATA_LAKE_SETTINGS).copied()?)?
    };
    let mut object: RawObject = ::serde_json::from_slice(body).ok()?;
    object.insert(DATA_LAKE_SETTINGS.to_string(), raw_value(&served)?);
    ::serde_json::to_vec(&object).ok()
}

/// `resp` as this service answers `operation`: a success whose settings carry the members the
/// served wire carries ([`served_success_body`]).
#[must_use]
pub fn with_served_success_body(operation: &str, resp: RtResponse) -> RtResponse {
    with_rewritten_success_body(resp, |body| served_success_body(operation, body))
}

#[cfg(test)]
mod tests {
    //! The rewriting rule, driven on bodies built by hand. The wire behaviour it adds up to —
    //! what a settings read answers for a catalog in each settings state, over this service's
    //! own wire — is `tests/all/served_data_lake_settings_members.rs`.

    use super::*;

    /// A read's body carrying `settings` as its `DataLakeSettings`.
    fn body(settings: &str) -> String {
        format!(r#"{{"DataLakeSettings":{settings}}}"#)
    }

    /// The create-default value that selects access control by IAM permissions: the single
    /// entry granting `ALL` to the IAM-allowed-principals group.
    fn iam_access_control_default() -> String {
        format!(
            r#"[{{"Principal":{{"DataLakePrincipalIdentifier":"{}"}},"Permissions":["{}"]}}]"#,
            crate::state::IAM_ALLOWED_PRINCIPALS,
            crate::state::DEFAULT_IAM_ACCESS_CONTROL_PERMISSION
        )
    }

    /// The settings a read answers, rewritten, as a JSON value.
    fn served(settings: &str) -> Value {
        let rendered = body(settings);
        let rewritten = served_success_body(GET_DATA_LAKE_SETTINGS, rendered.as_bytes())
            .unwrap_or_else(|| panic!("case {settings:?}: expected a rewritten body"));
        let document: Value =
            ::serde_json::from_slice(&rewritten).expect("the rewritten body is JSON");
        document[DATA_LAKE_SETTINGS].clone()
    }

    /// RULE: the grant flag reports the COMPLEMENT of the create-time default grant to the
    /// IAM-allowed-principals group — `false` while either create-default holds it, `true`
    /// once neither does. The rows differ along which create-default holds the grant, whether
    /// a member is empty or absent, and whether an entry grants to someone else.
    #[test]
    fn the_grant_flag_reports_whether_the_group_still_holds_the_default_grant() {
        let default = iam_access_control_default();
        let rows: Vec<(&str, String, bool)> = vec![
            (
                "both create-defaults under IAM access control",
                format!(
                    r#"{{"CreateDatabaseDefaultPermissions":{default},
                        "CreateTableDefaultPermissions":{default}}}"#
                ),
                false,
            ),
            (
                "the database create-default alone",
                format!(r#"{{"CreateDatabaseDefaultPermissions":{default}}}"#),
                false,
            ),
            (
                "the table create-default alone",
                format!(r#"{{"CreateTableDefaultPermissions":{default}}}"#),
                false,
            ),
            (
                "both create-defaults emptied",
                r#"{"CreateDatabaseDefaultPermissions":[],"CreateTableDefaultPermissions":[]}"#
                    .to_string(),
                true,
            ),
            (
                // One member emptied while the other still hands the group its default
                // grant: the group is still granted on at this catalog, and one flag
                // reports the catalog.
                "the database create-default emptied, the table one holding the grant",
                format!(
                    r#"{{"CreateDatabaseDefaultPermissions":[],
                        "CreateTableDefaultPermissions":{default}}}"#
                ),
                false,
            ),
            (
                "settings naming neither create-default",
                r#"{"DataLakeAdmins":[]}"#.to_string(),
                true,
            ),
            (
                "a create-default granting to someone else",
                r#"{"CreateDatabaseDefaultPermissions":[{"Principal":
                    {"DataLakePrincipalIdentifier":"arn:aws:iam::111122223333:role/a"},
                    "Permissions":["ALL"]}]}"#
                    .to_string(),
                true,
            ),
            (
                // A member present in a form this reading cannot follow says nothing about
                // the grant, so it is read as still holding it.
                "a create-default this reading cannot follow",
                r#"{"CreateDatabaseDefaultPermissions":"not a list"}"#.to_string(),
                false,
            ),
        ];

        for (case, settings, disallowed) in rows {
            let answered = served(&settings);
            assert_eq!(
                answered[DISALLOW_GRANT_ON_IAM_ALLOWED_PRINCIPALS].as_bool(),
                Some(disallowed),
                "case {case:?}: expected {disallowed}, got {answered}"
            );
        }
    }

    /// RULE: the source-identity flag reports whether the documented `Parameters` key carries
    /// the value that turns the setting on, whatever case it is spelled in. The rows differ
    /// along the value the key carries, its spelling, whether another key sits beside it, and
    /// whether the map is there at all.
    #[test]
    fn the_source_identity_flag_reports_the_parameter_that_sets_it() {
        let rows: Vec<(&str, String, bool)> = vec![
            (
                "the setting on",
                r#"{"Parameters":{"SET_SOURCE_IDENTITY":"TRUE"}}"#.to_string(),
                true,
            ),
            (
                "the setting on, spelled in lower case",
                r#"{"Parameters":{"SET_SOURCE_IDENTITY":"true"}}"#.to_string(),
                true,
            ),
            (
                "the setting off",
                r#"{"Parameters":{"SET_SOURCE_IDENTITY":"FALSE"}}"#.to_string(),
                false,
            ),
            (
                "the setting on beside another documented key",
                r#"{"Parameters":{"CROSS_ACCOUNT_VERSION":"4","SET_SOURCE_IDENTITY":"TRUE"}}"#
                    .to_string(),
                true,
            ),
            (
                "parameters naming the key at all",
                r#"{"Parameters":{"CROSS_ACCOUNT_VERSION":"1"}}"#.to_string(),
                false,
            ),
            ("no parameters at all", "{}".to_string(), false),
        ];

        for (case, settings, on) in rows {
            let answered = served(&settings);
            assert_eq!(
                answered[SET_SOURCE_IDENTITY].as_bool(),
                Some(on),
                "case {case:?}: expected {on}, got {answered}"
            );
        }
    }

    /// RULE: the allow-list member carries the SAME list the modelled member does, and the
    /// empty list for settings naming no account. The rows differ along how many accounts are
    /// allowed and whether the modelled member is empty or absent.
    #[test]
    fn the_allow_list_member_carries_the_modelled_list() {
        let rows: Vec<(&str, String)> = vec![
            (
                "one account allowed",
                r#"{"ExternalDataFilteringAllowList":
                    [{"DataLakePrincipalIdentifier":"111122223333"}]}"#
                    .to_string(),
            ),
            (
                "two accounts allowed",
                r#"{"ExternalDataFilteringAllowList":
                    [{"DataLakePrincipalIdentifier":"111122223333"},
                     {"DataLakePrincipalIdentifier":"210987654321"}]}"#
                    .to_string(),
            ),
            (
                "no account allowed",
                r#"{"ExternalDataFilteringAllowList":[]}"#.to_string(),
            ),
            ("settings naming no allow list", "{}".to_string()),
        ];

        for (case, settings) in rows {
            let answered = served(&settings);
            let modelled: Value = ::serde_json::from_str::<Value>(&settings)
                .expect("the row's settings are JSON")
                .get(EXTERNAL_DATA_FILTERING_ALLOW_LIST)
                .cloned()
                .unwrap_or_else(|| ::serde_json::json!([]));
            assert_eq!(
                answered[WHITELISTED_FOR_EXTERNAL_DATA_FILTERING], modelled,
                "case {case:?}: expected {modelled}, got {answered}"
            );
        }
    }

    /// RULE: every value the body already carried is written back byte for byte — the
    /// modelled members above all, whose rendering is the framework renderer's. The rows
    /// differ along the kind of value sitting beside the settings.
    #[test]
    fn every_value_the_body_already_carried_is_written_back_unchanged() {
        for (case, settings, kept) in [
            (
                "escaped text",
                r#"{"DataLakeAdmins":[{"DataLakePrincipalIdentifier":"a \"quoted\" name"}]}"#,
                r#"a \"quoted\" name"#,
            ),
            (
                "a trailing zero a shorter rendering would drop",
                r#"{"Parameters":{"CROSS_ACCOUNT_VERSION":"5"},"Score":1.2500}"#,
                "1.2500",
            ),
        ] {
            let rendered = body(settings);
            let rewritten = served_success_body(GET_DATA_LAKE_SETTINGS, rendered.as_bytes())
                .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
            let text = String::from_utf8(rewritten).expect("the rewritten body is text");
            assert!(
                text.contains(kept),
                "case {case:?}: expected {kept:?} written back unchanged, got {text}"
            );
        }
    }

    /// Nothing to rewrite: another operation's body — the settings WRITE above all, whose
    /// answer carries no settings structure — a body carrying no settings member, one already
    /// carrying all three served members, one whose settings are not an object, and one that
    /// is not JSON.
    #[test]
    fn a_body_this_rule_does_not_own_is_left_alone() {
        let settings = body(r#"{"DataLakeAdmins":[]}"#);
        for operation in ["PutDataLakeSettings", "ListPermissions"] {
            assert!(
                served_success_body(operation, settings.as_bytes()).is_none(),
                "case {operation:?}: the body must be left alone"
            );
        }

        for (case, rendered) in [
            ("no settings member", r#"{"Other":{}}"#),
            (
                "already served",
                r#"{"DataLakeSettings":{"DisallowGrantOnIAMAllowedPrincipals":true,
                    "SetSourceIdentity":false,"WhitelistedForExternalDataFiltering":[]}}"#,
            ),
            ("the settings are not an object", r#"{"DataLakeSettings":null}"#),
            ("not an object", "[]"),
            ("not JSON", "<Error/>"),
        ] {
            assert!(
                served_success_body(GET_DATA_LAKE_SETTINGS, rendered.as_bytes()).is_none(),
                "case {case:?}: the body must be left alone"
            );
        }
    }

    /// RULE: a body already carrying ONE of the three keeps the value it carries for that one
    /// and still reports the other two — so a model refreshed to declare one member cannot
    /// cost a client the others. The rows differ along which member the body already carries.
    #[test]
    fn a_member_the_body_already_carries_is_kept_and_the_others_are_still_reported() {
        // (the member already carried, the value it carries, the members still to report)
        let rows: [(&str, &str, [&str; 2]); 3] = [
            (
                DISALLOW_GRANT_ON_IAM_ALLOWED_PRINCIPALS,
                "true",
                [SET_SOURCE_IDENTITY, WHITELISTED_FOR_EXTERNAL_DATA_FILTERING],
            ),
            (
                SET_SOURCE_IDENTITY,
                "true",
                [
                    DISALLOW_GRANT_ON_IAM_ALLOWED_PRINCIPALS,
                    WHITELISTED_FOR_EXTERNAL_DATA_FILTERING,
                ],
            ),
            (
                WHITELISTED_FOR_EXTERNAL_DATA_FILTERING,
                r#"[{"DataLakePrincipalIdentifier":"111122223333"}]"#,
                [
                    DISALLOW_GRANT_ON_IAM_ALLOWED_PRINCIPALS,
                    SET_SOURCE_IDENTITY,
                ],
            ),
        ];

        for (carried, value, others) in rows {
            let settings = format!(r#"{{"{carried}":{value},"DataLakeAdmins":[]}}"#);
            let answered = served(&settings);
            let kept: Value = ::serde_json::from_str(value).expect("the row's value is JSON");
            assert_eq!(
                answered[carried], kept,
                "case {carried:?}: the value the body carried must be kept, got {answered}"
            );
            for member in others {
                assert!(
                    answered.get(member).is_some(),
                    "case {carried:?}: expected {member:?} reported beside it, got {answered}"
                );
            }
        }
    }

    /// A failure is never rewritten: its body is this service's own refusal, whose wording
    /// belongs to the error path.
    #[test]
    fn a_failure_body_is_left_alone() {
        let refusal = r#"{"Message":"no","DataLakeSettings":{}}"#;
        let resp = RtResponse::new(
            ::aws_smithy_runtime_api::http::StatusCode::try_from(400u16).expect("a status"),
            ::aws_smithy_types::body::SdkBody::from(refusal),
        );
        let answered = with_served_success_body(GET_DATA_LAKE_SETTINGS, resp);
        assert_eq!(
            answered.body().bytes().expect("bytes"),
            refusal.as_bytes(),
            "a failure body must be byte-identical"
        );
    }
}
