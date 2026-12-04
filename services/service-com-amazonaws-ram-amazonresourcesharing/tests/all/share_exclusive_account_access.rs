// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the CONFIGURATION structure every operation that projects a
//! resource share reports beside the share's identity.
//!
//! The rule under test: a `ResourceShare` always carries `resourceShareConfiguration`
//! with every flag the structure has on the wire set to an explicit boolean — the value
//! the create named, or this service's default (false) for one it left out — so a caller
//! never has to tell an absent member from "unknown". The structure's flags are
//! `retainSharingOnAccountLeaveOrganization`, which the model declares
//! (`smithy_query(query="shape",shape="ResourceShareConfiguration")`), and
//! `exclusiveAccountAccess`, which the wire carries and the model does not
//! (`share_configuration_wire::WIRE_EXCLUSIVE_ACCOUNT_ACCESS_MEMBER`).
//!
//! The rows differ along what the rule generalises over: which of the two flags the
//! request names and what it sets each to. Each row is then asserted on every operation
//! that reports a share — the create, the read, the update that renames it — and after a
//! tag write, so a later read of the same record reports what the create stored.
//!
//! `share_tags_and_configuration.rs` owns the configuration's place beside a share's tag
//! set; this suite owns the structure's own flags.

use serde_json::{json, Value};

// Every suite in this crate calls the service the one way: through `tests/all/harness.rs`.
use super::harness::*;

/// The flags `resourceShareConfiguration` carries on the wire, in the order the
/// configuration's schema lists them.
const CONFIGURATION_FLAGS: [&str; 2] = [
    "retainSharingOnAccountLeaveOrganization",
    "exclusiveAccountAccess",
];

/// A row of the configuration-projection table.
struct ConfigurationCase {
    case: &'static str,
    /// The `resourceShareConfiguration` the create request carries, if any.
    requested: Option<Value>,
    /// `retainSharingOnAccountLeaveOrganization` every read must report.
    retain: bool,
    /// `exclusiveAccountAccess` every read must report.
    exclusive: bool,
}

fn cases() -> Vec<ConfigurationCase> {
    vec![
        ConfigurationCase {
            case: "no configuration at all",
            requested: None,
            retain: false,
            exclusive: false,
        },
        ConfigurationCase {
            case: "an empty configuration structure",
            requested: Some(json!({})),
            retain: false,
            exclusive: false,
        },
        ConfigurationCase {
            case: "only the exclusive-account-access flag, set",
            requested: Some(json!({ "exclusiveAccountAccess": true })),
            retain: false,
            exclusive: true,
        },
        ConfigurationCase {
            case: "only the exclusive-account-access flag, spelled out as the default",
            requested: Some(json!({ "exclusiveAccountAccess": false })),
            retain: false,
            exclusive: false,
        },
        ConfigurationCase {
            case: "only the retention flag, set",
            requested: Some(json!({ "retainSharingOnAccountLeaveOrganization": true })),
            retain: true,
            exclusive: false,
        },
        ConfigurationCase {
            case: "both flags set",
            requested: Some(json!({
                "retainSharingOnAccountLeaveOrganization": true,
                "exclusiveAccountAccess": true,
            })),
            retain: true,
            exclusive: true,
        },
        ConfigurationCase {
            case: "both flags spelled out as the defaults",
            requested: Some(json!({
                "retainSharingOnAccountLeaveOrganization": false,
                "exclusiveAccountAccess": false,
            })),
            retain: false,
            exclusive: false,
        },
        ConfigurationCase {
            case: "retention set beside the exclusive flag at its default",
            requested: Some(json!({
                "retainSharingOnAccountLeaveOrganization": true,
                "exclusiveAccountAccess": false,
            })),
            retain: true,
            exclusive: false,
        },
    ]
}

/// The configuration one reported share carries. A share that reports no structure, or
/// reports something that is not an object, fails the case: the structure is reported on
/// every share.
fn configuration_of(case: &str, selector: &str, share: &Value) -> serde_json::Map<String, Value> {
    share
        .get("resourceShareConfiguration")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}/{selector}: expected a resourceShareConfiguration object, \
                 got {share:?}"
            )
        })
}

/// Assert the share `selector` reported carries the configuration this row expects: both
/// flags, each an explicit boolean with the expected value, and no other member.
fn assert_configuration(case: &ConfigurationCase, selector: &str, share: &Value) {
    let configuration = configuration_of(case.case, selector, share);
    let reported: Vec<String> = configuration.keys().cloned().collect();
    for flag in CONFIGURATION_FLAGS {
        assert!(
            reported.iter().any(|member| member == flag),
            "case {:?}/{selector}: the configuration must carry {flag} as an explicit \
             boolean, got {configuration:?}",
            case.case
        );
    }
    assert_eq!(
        reported.len(),
        CONFIGURATION_FLAGS.len(),
        "case {:?}/{selector}: the configuration must carry exactly {:?}, got \
         {configuration:?}",
        case.case,
        CONFIGURATION_FLAGS
    );
    for (flag, expected) in [
        (CONFIGURATION_FLAGS[0], case.retain),
        (CONFIGURATION_FLAGS[1], case.exclusive),
    ] {
        let actual = configuration.get(flag).and_then(Value::as_bool);
        assert_eq!(
            actual,
            Some(expected),
            "case {:?}/{selector}: expected {flag} = {expected}, got {actual:?} in \
             {configuration:?}",
            case.case
        );
    }
}

#[tokio::test]
async fn every_reported_share_carries_both_configuration_flags_as_explicit_booleans() {
    let router = emulator();

    for case in cases() {
        let name = format!(
            "configuration-{}",
            case.case.replace([' ', ',', '-'], "_")
        );
        let mut request = json!({ "name": name, "resourceArns": [LOCAL_RESOURCE] });
        if let Some(requested) = case.requested.clone() {
            request
                .as_object_mut()
                .expect("the request body is an object")
                .insert("resourceShareConfiguration".to_string(), requested);
        }

        let created = create_ok(&router, case.case, &request).await;
        let arn = arn_of(case.case, &created);
        assert_configuration(&case, "create", &created);

        // The read reports the record the create stored, however the share is selected.
        for (selector, body) in [
            (
                "read by arn",
                json!({ "resourceOwner": "SELF", "resourceShareArns": [arn] }),
            ),
            (
                "read by name",
                json!({ "resourceOwner": "SELF", "name": name }),
            ),
        ] {
            let (status, listed) = get_shares(&router, &body).await;
            assert_eq!(
                status, 200,
                "case {:?}/{selector}: expected 200, got {status} with {listed:?}",
                case.case
            );
            let share = only_share(case.case, &listed);
            assert_configuration(&case, selector, &share);
        }

        // A rename changes the name and nothing else, so the update's own projection and
        // the next read both still report the stored configuration.
        let renamed = format!("{name}-renamed");
        let (status, updated) = update(
            &router,
            &json!({ "resourceShareArn": arn, "name": renamed }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: update expected 200, got {status} with {updated:?}",
            case.case
        );
        let share = updated
            .get("resourceShare")
            .cloned()
            .unwrap_or_else(|| panic!("case {:?}: update reported no resourceShare", case.case));
        assert_configuration(&case, "update", &share);

        // A tag write touches the tag set only.
        let (status, tagged) = tag_resource(
            &router,
            &json!({
                "resourceShareArn": arn,
                "tags": [{ "key": "team", "value": "platform" }],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: tag expected 200, got {status} with {tagged:?}",
            case.case
        );
        let (status, listed) = get_shares(
            &router,
            &json!({ "resourceOwner": "SELF", "resourceShareArns": [arn] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: read after tag expected 200, got {status} with {listed:?}",
            case.case
        );
        let share = only_share(case.case, &listed);
        assert_configuration(&case, "read after tag", &share);
    }
}

#[tokio::test]
async fn two_creates_that_differ_only_in_the_exclusive_flag_are_different_requests() {
    let router = emulator();

    // The flag is part of what a share is created with, so it is part of what a reused
    // client token is checked against: the same token with a different flag is the
    // modelled mismatch, and with the same flag is the first call's own answer.
    let token = "configuration-token";
    let first = json!({
        "name": "configuration-token-share",
        "clientToken": token,
        "resourceShareConfiguration": { "exclusiveAccountAccess": true },
    });
    let created = create_ok(&router, "first create", &first).await;
    let arn = arn_of("first create", &created);

    let (status, repeated) = create(&router, &first).await;
    assert_eq!(
        status, 200,
        "case \"same token, same flag\": expected 200, got {status} with {repeated:?}"
    );
    let repeated_share = repeated
        .get("resourceShare")
        .cloned()
        .unwrap_or_else(|| panic!("case \"same token, same flag\": no resourceShare"));
    assert_eq!(
        arn_of("same token, same flag", &repeated_share),
        arn,
        "case \"same token, same flag\": expected the first share back, got {repeated_share:?}"
    );

    let (status, mismatched) = create(
        &router,
        &json!({
            "name": "configuration-token-share",
            "clientToken": token,
            "resourceShareConfiguration": { "exclusiveAccountAccess": false },
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"same token, other flag\": expected 400, got {status} with {mismatched:?}"
    );
    assert_eq!(
        error_code(&mismatched),
        "IdempotentParameterMismatchException",
        "case \"same token, other flag\": wrong error, got {mismatched:?}"
    );
}
