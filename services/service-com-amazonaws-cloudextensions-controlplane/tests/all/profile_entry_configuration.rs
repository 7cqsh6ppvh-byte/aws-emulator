// SPDX-License-Identifier: CC0-1.0

//! What a profile entry's DERIVED members are computed from: the version its policy
//! selects, the settings in force, the capabilities it approves, and the interfaces it
//! configures.
//!
//! The rules under test, each asserted over a table of inputs:
//!
//! * a version selector is a version PREFIX, and the release an entry runs is the highest
//!   release that prefix admits — compared numerically, so `1.10.1` is later than `1.2.0`;
//! * an entry under the `MANUAL` update strategy does not adopt a later release, so its
//!   selector has to name one release and an entry with no selector is pinned to the
//!   release it was created against;
//! * the settings in force are the submitted values over the defaults the release declares
//!   for the settings nothing was submitted for;
//! * an approved capability's specification is the one the release declares at that path;
//! * a request that names a setting, a capability path or an interface the release does not
//!   declare is refused, and stores nothing.

use serde_json::{json, Value};

use crate::harness::{
    call, create_entry, create_profile, emulator, error_code, field_constraint, id_of,
    semantic_error, CACHE_EXTENSION, PARAMETERS_EXTENSION, SECRETS_EXTENSION,
};

/// The releases the seeded catalog publishes for [`SECRETS_EXTENSION`], newest last.
const SECRETS_RELEASES: &[&str] = &["1.0.0", "1.2.0", "1.10.1", "2.0.0"];

/// One version policy, and the release it selects out of [`SECRETS_RELEASES`].
struct VersionCase {
    case: &'static str,
    /// The `versionPolicy` the request carries, or `Value::Null` for no policy at all.
    policy: Value,
    /// The release the entry is expected to resolve to.
    resolved: &'static str,
}

#[tokio::test]
async fn a_version_policy_selects_the_highest_release_its_selector_admits() {
    let latest = SECRETS_RELEASES
        .last()
        .copied()
        .expect("the catalog publishes releases");
    for (row, VersionCase { case, policy, resolved }) in [
        VersionCase {
            case: "no policy at all tracks the latest release",
            policy: Value::Null,
            resolved: "2.0.0",
        },
        VersionCase {
            case: "a major-only selector takes the highest minor and patch",
            policy: json!({ "updateStrategy": "AUTOMATIC", "versionSelector": "1" }),
            resolved: "1.10.1",
        },
        VersionCase {
            case: "a wildcard minor is the same prefix spelled out",
            policy: json!({ "updateStrategy": "AUTOMATIC", "versionSelector": "1.x" }),
            resolved: "1.10.1",
        },
        VersionCase {
            case: "a wildcard minor and patch",
            policy: json!({ "versionSelector": "1.x.x" }),
            resolved: "1.10.1",
        },
        VersionCase {
            case: "a pinned minor takes the highest patch inside it",
            policy: json!({ "updateStrategy": "AUTOMATIC", "versionSelector": "1.2" }),
            resolved: "1.2.0",
        },
        VersionCase {
            case: "a pinned minor with a wildcard patch",
            policy: json!({ "versionSelector": "1.2.X" }),
            resolved: "1.2.0",
        },
        VersionCase {
            case: "a minor whose number is not the highest textually",
            policy: json!({ "versionSelector": "1.10" }),
            resolved: "1.10.1",
        },
        VersionCase {
            case: "an exact selector names one release",
            policy: json!({ "updateStrategy": "AUTOMATIC", "versionSelector": "1.0.0" }),
            resolved: "1.0.0",
        },
        VersionCase {
            case: "an exact selector under the manual strategy",
            policy: json!({ "updateStrategy": "MANUAL", "versionSelector": "1.2.0" }),
            resolved: "1.2.0",
        },
        VersionCase {
            case: "the manual strategy with no selector pins the release at creation",
            policy: json!({ "updateStrategy": "MANUAL" }),
            resolved: "2.0.0",
        },
        VersionCase {
            case: "a selector for the newest major",
            policy: json!({ "versionSelector": "2" }),
            resolved: "2.0.0",
        },
    ]
    .into_iter()
    .enumerate()
    {
        let router = emulator();
        let profile = format!("version-case-{row:02}");
        create_profile(&router, &profile).await;
        let mut request = json!({});
        if !policy.is_null() {
            request["versionPolicy"] = policy.clone();
        }
        let (status, entry) = create_entry(&router, &profile, SECRETS_EXTENSION, request).await;
        assert_eq!(status, 201, "case {case:?}: got {entry}");
        assert_eq!(
            entry["resolvedVersion"],
            json!(resolved),
            "case {case:?}: got {entry}"
        );
        assert_eq!(
            entry["latestVersion"],
            json!(latest),
            "case {case:?}: the latest release is reported whether or not the policy \
             selects it, got {entry}"
        );
        assert_eq!(
            entry["versionPolicy"],
            match policy.is_null() {
                true => Value::Null,
                false => policy,
            },
            "case {case:?}: the policy is reported as it was stored, got {entry}"
        );

        // A read reports the same release the create did.
        let (_, read) = call(
            &router,
            "GET",
            &format!("/profiles/{profile}/entries/{}", id_of(&entry)),
            None,
        )
        .await;
        assert_eq!(read, entry, "case {case:?}: a read must report the same entry");
    }
}

/// One version policy no release satisfies, or that the strategy does not admit.
struct RefusedVersionCase {
    case: &'static str,
    policy: Value,
}

#[tokio::test]
async fn a_version_policy_that_selects_no_release_is_refused() {
    for (row, RefusedVersionCase { case, policy }) in [
        RefusedVersionCase {
            case: "a major the extension never released",
            policy: json!({ "versionSelector": "3" }),
        },
        RefusedVersionCase {
            case: "a minor inside a released major that was never released",
            policy: json!({ "versionSelector": "1.9" }),
        },
        RefusedVersionCase {
            case: "an exact version that was never released",
            policy: json!({ "versionSelector": "2.0.1" }),
        },
        RefusedVersionCase {
            case: "an open selector under the manual strategy",
            policy: json!({ "updateStrategy": "MANUAL", "versionSelector": "1" }),
        },
        RefusedVersionCase {
            case: "a wildcard selector under the manual strategy",
            policy: json!({ "updateStrategy": "MANUAL", "versionSelector": "1.x" }),
        },
        RefusedVersionCase {
            case: "a minor-pinned selector under the manual strategy",
            policy: json!({ "updateStrategy": "MANUAL", "versionSelector": "1.2" }),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let router = emulator();
        let profile = format!("refused-case-{row:02}");
        create_profile(&router, &profile).await;
        let (status, refused) = create_entry(
            &router,
            &profile,
            SECRETS_EXTENSION,
            json!({ "versionPolicy": policy }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: got {refused}"
        );
        let (field, constraint) = field_constraint(&refused)
            .unwrap_or_else(|| panic!("case {case:?}: no fieldConstraint in {refused}"));
        assert_eq!(
            field, "versionPolicy.versionSelector",
            "case {case:?}: the refusal names the nested member, got {refused}"
        );
        assert!(
            !constraint.is_empty(),
            "case {case:?}: the refusal states the requirement, got {refused}"
        );

        // A refused create stores nothing.
        let (_, read) = call(&router, "GET", &format!("/profiles/{profile}"), None).await;
        assert_eq!(
            read["entryCount"],
            json!(0),
            "case {case:?}: a refused create stores no entry, got {read}"
        );
    }
}

/// One submitted `settings` document, and the settings in force that result from it.
struct SettingsCase {
    case: &'static str,
    extension: &'static str,
    /// The `settings` the request carries, or `Value::Null` for none at all.
    settings: Value,
    /// The `effectiveSettings` the entry is expected to report.
    effective: Value,
}

#[tokio::test]
async fn the_settings_in_force_are_the_submitted_values_over_the_declared_defaults() {
    for (row, SettingsCase {
        case,
        extension,
        settings,
        effective,
    }) in [
        SettingsCase {
            case: "nothing submitted leaves every declared default in force",
            extension: SECRETS_EXTENSION,
            settings: Value::Null,
            effective: json!({ "cacheTtlSeconds": 300, "refreshOnStart": true }),
        },
        SettingsCase {
            case: "a submitted value replaces its own default only",
            extension: SECRETS_EXTENSION,
            settings: json!({ "cacheTtlSeconds": 60 }),
            effective: json!({ "cacheTtlSeconds": 60, "refreshOnStart": true }),
        },
        SettingsCase {
            case: "a setting the release declares no default for is carried as submitted",
            extension: SECRETS_EXTENSION,
            settings: json!({ "secretId": "arn:aws:secretsmanager:us-west-2:000000000000:secret:db" }),
            effective: json!({
                "secretId": "arn:aws:secretsmanager:us-west-2:000000000000:secret:db",
                "cacheTtlSeconds": 300,
                "refreshOnStart": true,
            }),
        },
        SettingsCase {
            case: "every declared setting submitted at once",
            extension: SECRETS_EXTENSION,
            settings: json!({
                "secretId": "arn:aws:secretsmanager:us-west-2:000000000000:secret:db",
                "cacheTtlSeconds": 0,
                "refreshOnStart": false,
            }),
            effective: json!({
                "secretId": "arn:aws:secretsmanager:us-west-2:000000000000:secret:db",
                "cacheTtlSeconds": 0,
                "refreshOnStart": false,
            }),
        },
        SettingsCase {
            case: "a group setting's declared defaults are an object of their own",
            extension: PARAMETERS_EXTENSION,
            settings: Value::Null,
            effective: json!({
                "parameterPath": "/",
                "advanced": { "decryptValues": false },
            }),
        },
        SettingsCase {
            case: "a value submitted inside a group leaves the group's siblings alone",
            extension: PARAMETERS_EXTENSION,
            settings: json!({ "advanced": { "decryptValues": true } }),
            effective: json!({
                "parameterPath": "/",
                "advanced": { "decryptValues": true },
            }),
        },
        SettingsCase {
            case: "the only declared setting of a single-release extension",
            extension: CACHE_EXTENSION,
            settings: json!({ "cacheDirectory": "/tmp/extension-cache" }),
            effective: json!({ "cacheDirectory": "/tmp/extension-cache" }),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let router = emulator();
        let profile = format!("settings-case-{row:02}");
        create_profile(&router, &profile).await;
        let mut request = json!({});
        if !settings.is_null() {
            request["settings"] = settings;
        }
        let (status, entry) = create_entry(&router, &profile, extension, request).await;
        assert_eq!(status, 201, "case {case:?}: got {entry}");
        assert_eq!(
            entry["effectiveSettings"], effective,
            "case {case:?}: got {entry}"
        );

        let (_, read) = call(
            &router,
            "GET",
            &format!("/profiles/{profile}/entries/{}", id_of(&entry)),
            None,
        )
        .await;
        assert_eq!(
            read["effectiveSettings"], effective,
            "case {case:?}: a read reports the same settings in force, got {read}"
        );
    }
}

/// One approved capability path, and the specification the release declares for it.
struct CapabilityCase {
    case: &'static str,
    extension: &'static str,
    path: &'static str,
    /// The `CapabilityDefinition` the catalog declares at `path`.
    definition: Value,
}

#[tokio::test]
async fn an_approved_capability_carries_the_specification_the_release_declares() {
    for (row, CapabilityCase {
        case,
        extension,
        path,
        definition,
    }) in [
        CapabilityCase {
            case: "a top-level AWS capability",
            extension: SECRETS_EXTENSION,
            path: "awsAccess",
            definition: json!({
                "aws": {
                    "services": {
                        "secretsmanager": ["GetSecretValue", "DescribeSecret"],
                    },
                },
            }),
        },
        CapabilityCase {
            case: "a capability declared inside a group setting, named by its dotted path",
            extension: PARAMETERS_EXTENSION,
            path: "advanced.kmsDecrypt",
            definition: json!({ "aws": { "services": { "kms": ["Decrypt"] } } }),
        },
        CapabilityCase {
            case: "a filesystem capability",
            extension: CACHE_EXTENSION,
            path: "cacheFiles",
            definition: json!({
                "filesystem": {
                    "directory": "/var/cache/cloudextensions",
                    "accessMode": "READ_WRITE",
                    "createMode": "PRIVATE",
                },
            }),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let router = emulator();
        let profile = format!("capability-case-{row:02}");
        create_profile(&router, &profile).await;
        let (status, entry) = create_entry(
            &router,
            &profile,
            extension,
            json!({ "approve": [path] }),
        )
        .await;
        assert_eq!(status, 201, "case {case:?}: got {entry}");
        assert_eq!(
            entry["approvedCapabilities"][path], definition,
            "case {case:?}: got {entry}"
        );
        assert_eq!(
            entry["approvedCapabilities"]
                .as_object()
                .map(|approved| approved.len())
                .unwrap_or_default(),
            1,
            "case {case:?}: only the approved path is reported, got {entry}"
        );

        let (_, read) = call(
            &router,
            "GET",
            &format!("/profiles/{profile}/entries/{}", id_of(&entry)),
            None,
        )
        .await;
        assert_eq!(
            read["approvedCapabilities"], entry["approvedCapabilities"],
            "case {case:?}: a read reports the same approvals, got {read}"
        );
    }
}

/// One request naming something the extension release does not declare.
struct UndeclaredCase {
    case: &'static str,
    extension: &'static str,
    /// The request members beside `extensionIdentifier`.
    request: Value,
    /// The `problem` code the refusal is expected to carry, when it carries a semantic
    /// error, and the `item` it names.
    problem: Option<(&'static str, &'static str)>,
    /// The `field` the refusal is expected to name, when it carries a field constraint.
    field: Option<&'static str>,
}

#[tokio::test]
async fn naming_something_the_extension_does_not_declare_is_refused() {
    for (row, UndeclaredCase {
        case,
        extension,
        request,
        problem,
        field,
    }) in [
        UndeclaredCase {
            case: "a setting the release does not declare",
            extension: SECRETS_EXTENSION,
            request: json!({ "settings": { "nosuchsetting": 1 } }),
            problem: Some(("UNKNOWN_SETTING", "settings.nosuchsetting")),
            field: None,
        },
        UndeclaredCase {
            case: "a setting of another extension",
            extension: SECRETS_EXTENSION,
            request: json!({ "settings": { "parameterPath": "/" } }),
            problem: Some(("UNKNOWN_SETTING", "settings.parameterPath")),
            field: None,
        },
        UndeclaredCase {
            case: "a capability path the release does not declare",
            extension: SECRETS_EXTENSION,
            request: json!({ "approve": ["nosuchcapability"] }),
            problem: Some(("UNKNOWN_CAPABILITY", "approve")),
            field: None,
        },
        UndeclaredCase {
            case: "a capability of another extension",
            extension: SECRETS_EXTENSION,
            request: json!({ "approve": ["cacheFiles"] }),
            problem: Some(("UNKNOWN_CAPABILITY", "approve")),
            field: None,
        },
        UndeclaredCase {
            case: "a nested capability path under a setting that is not a group",
            extension: PARAMETERS_EXTENSION,
            request: json!({ "approve": ["parameterPath.kmsDecrypt"] }),
            problem: Some(("UNKNOWN_CAPABILITY", "approve")),
            field: None,
        },
        UndeclaredCase {
            case: "an interface the release does not declare",
            extension: SECRETS_EXTENSION,
            request: json!({ "interfaces": { "nosuchiface": { "http": {} } } }),
            problem: Some(("UNKNOWN_INTERFACE", "interfaces.nosuchiface")),
            field: None,
        },
        UndeclaredCase {
            case: "an interface on an extension that declares none",
            extension: PARAMETERS_EXTENSION,
            request: json!({ "interfaces": { "httpApi": { "http": {} } } }),
            problem: Some(("UNKNOWN_INTERFACE", "interfaces.httpApi")),
            field: None,
        },
        UndeclaredCase {
            case: "a base path, which the service sets and a request may not",
            extension: SECRETS_EXTENSION,
            request: json!({
                "interfaces": { "httpApi": { "http": { "basePath": "mine" } } },
            }),
            problem: None,
            field: Some("interfaces.httpApi.http.basePath"),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let router = emulator();
        let profile = format!("undeclared-case-{row:02}");
        create_profile(&router, &profile).await;
        let (status, refused) = create_entry(&router, &profile, extension, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: got {refused}"
        );
        assert_eq!(
            refused["reason"],
            json!("FIELD_VALIDATION_FAILED"),
            "case {case:?}: got {refused}"
        );
        if let Some((expected_problem, expected_item)) = problem {
            assert_eq!(
                semantic_error(&refused),
                Some((expected_problem.to_string(), expected_item.to_string())),
                "case {case:?}: got {refused}"
            );
        }
        if let Some(expected_field) = field {
            let (named, _) = field_constraint(&refused)
                .unwrap_or_else(|| panic!("case {case:?}: no fieldConstraint in {refused}"));
            assert_eq!(named, expected_field, "case {case:?}: got {refused}");
        }

        let (_, read) = call(&router, "GET", &format!("/profiles/{profile}"), None).await;
        assert_eq!(
            read["entryCount"],
            json!(0),
            "case {case:?}: a refused create stores no entry, got {read}"
        );
    }
}

/// `Settings` is free-form JSON, so nothing in the model bounds how deeply a document
/// nests and the server bounds it itself: a document inside the ceiling is stored and
/// merged, and one past it is refused with the modelled `ValidationException` naming
/// `settings` — never walked, since every walk over a stored document would descend it.
#[tokio::test]
async fn a_settings_document_nested_past_the_ceiling_is_refused() {
    let ceiling = service_com_amazonaws_cloudextensions_controlplane::state::MAX_SETTINGS_DEPTH;
    // `levels` objects nested one inside the other, the outermost being the document
    // itself, so the document's depth IS `levels`. Every key is `advanced`, a setting the
    // extension declares, so a refusal is about the depth and nothing else.
    let nested = |levels: usize| {
        let mut value = json!({});
        for _ in 1..levels {
            value = json!({ "advanced": value });
        }
        value
    };

    for (case, levels, accepted) in [
        ("one level", 1, true),
        ("two levels", 2, true),
        ("exactly the ceiling", ceiling, true),
        ("one level past the ceiling", ceiling + 1, false),
        // Well past the service's ceiling, and still inside the boundary's own nesting
        // limit (127), so what refuses this row is the handler's rule and not the
        // deserializer's.
        ("far past the ceiling", ceiling + 40, false),
    ] {
        let router = emulator();
        let profile = format!("depth-case-{levels:04}");
        create_profile(&router, &profile).await;
        let (status, answer) = create_entry(
            &router,
            &profile,
            PARAMETERS_EXTENSION,
            json!({ "settings": nested(levels) }),
        )
        .await;
        if accepted {
            assert_eq!(
                status, 201,
                "case {case:?}: a document inside the ceiling is stored, got {answer}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {answer}"
        );
        assert_eq!(
            error_code(&answer),
            "ValidationException",
            "case {case:?}: got {answer}"
        );
        let (field, constraint) = field_constraint(&answer)
            .unwrap_or_else(|| panic!("case {case:?}: no fieldConstraint in {answer}"));
        assert_eq!(field, "settings", "case {case:?}: got {answer}");
        assert!(
            constraint.contains(&ceiling.to_string()),
            "case {case:?}: the refusal states the ceiling it exceeded, got {constraint:?}"
        );
        let (_, read) = call(&router, "GET", &format!("/profiles/{profile}"), None).await;
        assert_eq!(
            read["entryCount"],
            json!(0),
            "case {case:?}: a refused create stores no entry, got {read}"
        );
    }
}

/// An interface the release declares is stored and reported as it was given, and an
/// entry's own execution role overrides the profile's default rather than being replaced
/// by it.
#[tokio::test]
async fn an_entry_keeps_the_interfaces_and_the_role_it_was_given() {
    let router = emulator();
    let (status, created) = call(
        &router,
        "POST",
        "/profiles",
        Some(&json!({
            "name": "overrides",
            "extensionDefaults": {
                "executionRole": "arn:aws:iam::000000000000:role/profile-default",
                "interfaceDefaults": { "http": { "authentication": { "none": true } } },
            },
        })),
    )
    .await;
    assert_eq!(status, 201, "create profile: got {created}");

    let (status, entry) = create_entry(
        &router,
        "overrides",
        SECRETS_EXTENSION,
        json!({
            "name": "secrets-http",
            "description": "serves secrets over http",
            "executionRole": "arn:aws:iam::000000000000:role/entry-own",
            "interfaces": {
                "httpApi": { "http": { "authentication": { "runtimeCredentials": {} } } },
            },
        }),
    )
    .await;
    assert_eq!(status, 201, "create entry: got {entry}");
    assert_eq!(
        entry["executionRole"],
        json!("arn:aws:iam::000000000000:role/entry-own"),
        "the entry's own role overrides the profile's default, got {entry}"
    );
    assert_eq!(
        entry["inherited"]["executionRole"],
        json!("arn:aws:iam::000000000000:role/profile-default"),
        "the profile's defaults are still reported as inherited, got {entry}"
    );
    assert_eq!(
        entry["inherited"]["interfaceDefaults"]["http"]["authentication"]["none"],
        json!(true),
        "the profile's interface defaults are reported as inherited, got {entry}"
    );
    assert_eq!(
        entry["interfaces"]["httpApi"]["http"]["authentication"]["runtimeCredentials"],
        json!({}),
        "the entry's own interface options are reported, got {entry}"
    );
    assert_eq!(
        entry["name"],
        json!("secrets-http"),
        "a submitted name is not replaced by the default, got {entry}"
    );
    assert_eq!(
        entry["description"],
        json!("serves secrets over http"),
        "got {entry}"
    );

    let (_, read) = call(
        &router,
        "GET",
        &format!("/profiles/overrides/entries/{}", id_of(&entry)),
        None,
    )
    .await;
    assert_eq!(read, entry, "a read must report the stored entry");
}
