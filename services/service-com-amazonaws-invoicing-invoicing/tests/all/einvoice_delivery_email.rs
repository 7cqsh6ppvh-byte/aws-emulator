// SPDX-License-Identifier: CC0-1.0

//! The e-invoice delivery EMAIL of a procurement portal preference — the production
//! address its create states and the test-environment address its test configuration
//! carries — driven end to end over this service's wire (`POST /` with
//! `X-Amz-Target: Invoicing.<OperationName>` and an awsJson1_0 body) through the same
//! `MultiServiceRouter` the production router mounts, on the harness
//! `refused_procurement_portal_writes` already carries for this plane.
//!
//! RULE under test: **a member the model gives a write of a preference is stored exactly
//! as that request stated it and reported by every read of the resource; a member of the
//! stored structure the write cannot state keeps the value it already had; a value outside
//! the member's modelled constraints is refused and stores nothing; and the request a
//! `ClientToken` identifies covers every member the write stores, so a repeat of the token
//! stating another value for one of them is a DIFFERENT request.** The delivery email is
//! the member this suite drives it on: `CreateProcurementPortalPreferenceRequest` and
//! `TestEnvPreferenceInput` each carry one, `PutProcurementPortalPreferenceRequest`
//! carries only the test configuration's, and `ProcurementPortalPreference` and its
//! `TestEnvPreference` each report one
//! (`smithy_query(query="shape",shape="CreateProcurementPortalPreferenceRequest,PutProcurementPortalPreferenceRequest,ProcurementPortalPreference,TestEnvPreference,TestEnvPreferenceInput")`).
//!
//! The rows span what the rule generalises over: the FORM an address takes inside the
//! member's own `@pattern`, both ends of its `@length` and one character past the upper
//! one, a write that states the member and one that omits it, the production address and
//! the test-environment one, and — for the token — which of the two a repeat changes.

use serde_json::{json, Value};

use crate::refused_procurement_portal_writes::{
    arn_of, call, emulator_with_engine, error_code, get_preference, minimal_create, ok,
    portal_at, version,
};

/// The member a read of a preference reports the production address in.
const PRODUCTION_EMAIL_MEMBER: &str = "EinvoiceDeliveryEmail";

/// The member a read reports the test configuration in.
const TEST_ENV_MEMBER: &str = "TestEnvPreference";

/// The member a refusal of either address names, as the wire spells it: the
/// lowerCamelCase form of the modelled member name.
const WIRE_MEMBER: &str = "einvoiceDeliveryEmail";

/// The error a value outside a modelled constraint is refused with
/// (`smithy_query(query="operation",operation="CreateProcurementPortalPreference")`:
/// `ValidationException`, `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The forms an address takes INSIDE the member's own constraints, which are
/// `EmailString`'s: `@length(min: 1, max: 1024)` and
/// `@pattern("^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$")`
/// (`smithy_query(query="shape", shape="EmailString")`). One row per part of that pattern
/// a local part or a domain can exercise.
const ACCEPTED_FORMS: &[(&str, &str)] = &[
    ("plain local part", "invoices@example.com"),
    ("dotted local part and a two-label suffix", "accounts.payable@example.co.uk"),
    ("plus tag", "ap+zip@example.com"),
    ("percent, underscore and hyphen", "a_b%c-d@sub.example-corp.io"),
    ("single-character local part", "a@example.com"),
];

/// The domain every generated address of this suite ends in, and the length it
/// contributes to an address built to a chosen total.
const DOMAIN: &str = "@example.com";

/// An address of exactly `total` characters, inside the member's `@pattern`: a local part
/// of repeated `a` in front of [`DOMAIN`]. Used to drive each end of the member's
/// `@length` and the character past its upper end.
fn email_of_length(total: usize) -> String {
    format!("{}{DOMAIN}", "a".repeat(total - DOMAIN.len()))
}

/// The test-environment configuration of a preference: every member
/// `TestEnvPreferenceInput` marks required, plus the address when one is stated.
fn test_env_preference(identifier: &str, email: Option<&str>) -> Value {
    let mut configuration = json!({
        "BuyerDomain": "NetworkID",
        "BuyerIdentifier": format!("TEST-BUYER-{identifier}"),
        "SupplierDomain": "NetworkID",
        "SupplierIdentifier": format!("TEST-SUPPLIER-{identifier}"),
    });
    if let Some(email) = email {
        configuration["EinvoiceDeliveryEmail"] = json!(email);
    }
    configuration
}

/// A configuration update of `arn` carrying every member
/// `PutProcurementPortalPreference` marks required.
fn minimal_update(arn: &str) -> Value {
    json!({
        "ProcurementPortalPreferenceArn": arn,
        "Contacts": [{"Name": "Updated Contact", "Email": "updated.contact@example.com"}],
        "EinvoiceDeliveryEnabled": true,
        "PurchaseOrderRetrievalEnabled": true,
    })
}

/// The address a reported preference carries, or `None` when it reports none.
fn production_email(preference: &Value) -> Option<&str> {
    preference.get(PRODUCTION_EMAIL_MEMBER).and_then(Value::as_str)
}

/// The address the reported test configuration carries, or `None` when the configuration
/// is absent or carries none.
fn test_env_email(preference: &Value) -> Option<&str> {
    preference
        .get(TEST_ENV_MEMBER)
        .and_then(|configuration| configuration.get(PRODUCTION_EMAIL_MEMBER))
        .and_then(Value::as_str)
}

#[tokio::test]
async fn every_stated_address_is_stored_and_reported_by_a_read() {
    let (router, _engine) = emulator_with_engine();

    // Rows: the forms the member's pattern admits, then each end of its `@length`. Each
    // row creates under its own identity, so it turns on the address alone, and states a
    // DIFFERENT address for the production plane and for the test environment, so neither
    // could be reported in place of the other.
    let mut rows: Vec<(String, String)> = ACCEPTED_FORMS
        .iter()
        .map(|(label, email)| ((*label).to_string(), (*email).to_string()))
        .collect();
    rows.push(("shortest form the pattern admits".to_string(), "a@b.co".to_string()));
    rows.push(("longest the length admits".to_string(), email_of_length(1024)));

    for (index, (label, email)) in rows.iter().enumerate() {
        let case = format!("{label} ({} characters)", email.len());
        let mut request = minimal_create(
            portal_at(index),
            &format!("email-buyer-{index}"),
            &format!("email-supplier-{index}"),
        );
        // Its own address, built to this row's index rather than from the production one,
        // so a row driving the upper end of the member's `@length` states a
        // test-environment address inside that same bound.
        let test_email = format!("test.{index}@example.com");
        request[PRODUCTION_EMAIL_MEMBER] = json!(email);
        request[TEST_ENV_MEMBER] =
            test_env_preference(&index.to_string(), Some(test_email.as_str()));

        let (status, created) =
            call(&router, "CreateProcurementPortalPreference", &request).await;
        assert_eq!(
            status, 200,
            "case {case}: expected an address inside the member's constraints to be \
             accepted, got {status} {created}"
        );
        let preference = get_preference(&router, &arn_of(&created)).await;
        assert_eq!(
            production_email(&preference),
            Some(email.as_str()),
            "case {case}: expected the preference to report the production address the \
             create stated, got {preference}"
        );
        assert_eq!(
            test_env_email(&preference),
            Some(test_email.as_str()),
            "case {case}: expected the test configuration to report the address the \
             create stated for it, got {preference}"
        );
    }
}

#[tokio::test]
async fn a_write_that_states_no_address_reports_none() {
    let (router, _engine) = emulator_with_engine();

    // Rows: what a create omits — both addresses, the production one only (the test
    // configuration is stated without its own), and the test-environment one only.
    let rows: [(&str, bool, Option<Value>); 3] = [
        ("neither address stated", false, None),
        (
            "test configuration without an address",
            false,
            Some(test_env_preference("none", None)),
        ),
        (
            "production address only",
            true,
            Some(test_env_preference("prod-only", None)),
        ),
    ];

    for (index, (case, states_production, configuration)) in rows.into_iter().enumerate() {
        let mut request = minimal_create(
            portal_at(index),
            &format!("absent-buyer-{index}"),
            &format!("absent-supplier-{index}"),
        );
        if states_production {
            request[PRODUCTION_EMAIL_MEMBER] = json!("stated@example.com");
        }
        if let Some(configuration) = configuration {
            request[TEST_ENV_MEMBER] = configuration;
        }

        let created = ok(&router, "CreateProcurementPortalPreference", &request).await;
        let preference = get_preference(&router, &arn_of(&created)).await;
        let expected_production = if states_production {
            Some("stated@example.com")
        } else {
            None
        };
        assert_eq!(
            production_email(&preference),
            expected_production,
            "case {case}: expected the production address {expected_production:?}, got \
             {preference}"
        );
        assert_eq!(
            test_env_email(&preference),
            None,
            "case {case}: expected no test-environment address, got {preference}"
        );
    }
}

#[tokio::test]
async fn an_update_states_the_test_environment_address_and_keeps_the_production_one() {
    let (router, _engine) = emulator_with_engine();

    let mut request = minimal_create(portal_at(0), "update-buyer", "update-supplier");
    request[PRODUCTION_EMAIL_MEMBER] = json!("production@example.com");
    request[TEST_ENV_MEMBER] = test_env_preference("update", Some("first.test@example.com"));
    let created = ok(&router, "CreateProcurementPortalPreference", &request).await;
    let arn = arn_of(&created);

    // Rows, applied in order to the one preference: the test configuration an update
    // states replaces the stored one, member for member, while the production address —
    // which `PutProcurementPortalPreferenceRequest` carries no member for — keeps the
    // value the create stored however many updates land on top of it.
    let rows: [(&str, Option<Value>, Option<&str>); 3] = [
        (
            "an update stating another test-environment address",
            Some(test_env_preference("update", Some("second.test@example.com"))),
            Some("second.test@example.com"),
        ),
        (
            "an update stating no test configuration at all",
            None,
            Some("second.test@example.com"),
        ),
        (
            "an update stating a test configuration without an address",
            Some(test_env_preference("update", None)),
            None,
        ),
    ];

    for (index, (case, configuration, expected)) in rows.into_iter().enumerate() {
        let mut update = minimal_update(&arn);
        if let Some(configuration) = configuration {
            update[TEST_ENV_MEMBER] = configuration;
        }
        ok(&router, "PutProcurementPortalPreference", &update).await;

        let preference = get_preference(&router, &arn).await;
        assert_eq!(
            test_env_email(&preference),
            expected,
            "case {case}: expected the test-environment address {expected:?}, got \
             {preference}"
        );
        assert_eq!(
            production_email(&preference),
            Some("production@example.com"),
            "case {case}: expected the production address the create stored to survive an \
             update that cannot state it, got {preference}"
        );
        assert_eq!(
            version(&preference),
            index as i64 + 2,
            "case {case}: expected the applied update to advance the version, got \
             {preference}"
        );
    }
}

#[tokio::test]
async fn a_token_repeat_that_states_another_address_is_another_request() {
    let (router, _engine) = emulator_with_engine();

    // Rows: which address the repeat changes. Each row creates under its own identity and
    // its own `ClientToken`, repeats the request UNCHANGED — the replay, which answers
    // with the ARN the first call minted rather than creating a second preference — and
    // then repeats the token stating another address, which is a different request and so
    // reaches the create: a second preference of an identity one already exists for, the
    // modelled conflict.
    let rows: [(&str, bool); 2] = [
        ("the production address", true),
        ("the test-environment address", false),
    ];

    for (index, (case, changes_production)) in rows.into_iter().enumerate() {
        let token = format!("token-{index}");
        let mut request = minimal_create(
            portal_at(index),
            &format!("token-buyer-{index}"),
            &format!("token-supplier-{index}"),
        );
        request["ClientToken"] = json!(token);
        request[PRODUCTION_EMAIL_MEMBER] = json!("first@example.com");
        request[TEST_ENV_MEMBER] =
            test_env_preference(&format!("token-{index}"), Some("first.test@example.com"));

        let created = ok(&router, "CreateProcurementPortalPreference", &request).await;
        let arn = arn_of(&created);

        let replayed = ok(&router, "CreateProcurementPortalPreference", &request).await;
        assert_eq!(
            arn_of(&replayed),
            arn,
            "case {case}: expected the unchanged repeat to replay the first call's ARN, \
             got {replayed}"
        );

        let mut changed = request.clone();
        if changes_production {
            changed[PRODUCTION_EMAIL_MEMBER] = json!("second@example.com");
        } else {
            changed[TEST_ENV_MEMBER] = test_env_preference(
                &format!("token-{index}"),
                Some("second.test@example.com"),
            );
        }
        let (status, body) =
            call(&router, "CreateProcurementPortalPreference", &changed).await;
        assert_eq!(
            status, 409,
            "case {case}: expected a repeat stating another address to be a different \
             request, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {case}: expected the conflict of the identity that already exists, got \
             {body}"
        );

        // Nothing of the preference moved: the refused request wrote nothing, and the
        // replay was not a second write.
        let preference = get_preference(&router, &arn).await;
        assert_eq!(
            production_email(&preference),
            Some("first@example.com"),
            "case {case}: expected the stored production address to be the first call's, \
             got {preference}"
        );
        assert_eq!(
            version(&preference),
            1,
            "case {case}: expected the preference to carry the version its one write left, \
             got {preference}"
        );
    }
}

#[tokio::test]
async fn a_token_repeat_of_an_update_follows_the_address_it_states() {
    let (router, _engine) = emulator_with_engine();

    let created = ok(
        &router,
        "CreateProcurementPortalPreference",
        &minimal_create(portal_at(0), "put-token-buyer", "put-token-supplier"),
    )
    .await;
    let arn = arn_of(&created);

    let mut update = minimal_update(&arn);
    update["ClientToken"] = json!("put-token");
    update[TEST_ENV_MEMBER] = test_env_preference("put-token", Some("first.test@example.com"));
    ok(&router, "PutProcurementPortalPreference", &update).await;
    let after_first = get_preference(&router, &arn).await;
    assert_eq!(
        version(&after_first),
        2,
        "expected the first update to advance the version, got {after_first}"
    );

    // The same token stating the same configuration is the SAME request: the write
    // happened once, so the version the first one left is still what a read reports.
    ok(&router, "PutProcurementPortalPreference", &update).await;
    let replayed = get_preference(&router, &arn).await;
    assert_eq!(
        version(&replayed),
        2,
        "expected the replay to leave the version its one write left, got {replayed}"
    );
    assert_eq!(
        test_env_email(&replayed),
        Some("first.test@example.com"),
        "expected the replay to report the address the applied update stored, got {replayed}"
    );

    // The same token stating ANOTHER address is a different request, so its write lands.
    let mut changed = update.clone();
    changed[TEST_ENV_MEMBER] = test_env_preference("put-token", Some("second.test@example.com"));
    ok(&router, "PutProcurementPortalPreference", &changed).await;
    let after_change = get_preference(&router, &arn).await;
    assert_eq!(
        test_env_email(&after_change),
        Some("second.test@example.com"),
        "expected the repeat stating another address to apply its write, got {after_change}"
    );
    assert_eq!(
        version(&after_change),
        3,
        "expected the applied write to advance the version, got {after_change}"
    );
}

#[tokio::test]
async fn an_address_outside_the_members_constraints_is_refused_and_stores_nothing() {
    let (router, _engine) = emulator_with_engine();

    // Rows: the forms a value outside the member's constraints takes — no domain
    // separator, a suffix shorter than the pattern admits, a character the local part
    // excludes, the empty string below the length's lower end, and one character past its
    // upper end.
    let too_long = email_of_length(1025);
    let rows: [(&str, &str); 5] = [
        ("no domain separator", "invoices.example.com"),
        ("suffix shorter than the pattern admits", "invoices@example.c"),
        ("a space in the local part", "ap invoices@example.com"),
        ("below the length's lower end", ""),
        ("one past the length's upper end", too_long.as_str()),
    ];

    for (index, (case, refused)) in rows.into_iter().enumerate() {
        // The same value is refused wherever the member appears: on the production
        // address of the create and on the test environment's own.
        for (plane, mut request) in [
            ("production", {
                let mut request = minimal_create(
                    portal_at(index),
                    &format!("refused-buyer-{index}"),
                    &format!("refused-supplier-{index}"),
                );
                request[PRODUCTION_EMAIL_MEMBER] = json!(refused);
                request
            }),
            ("test environment", {
                let mut request = minimal_create(
                    portal_at(index),
                    &format!("refused-buyer-{index}"),
                    &format!("refused-supplier-{index}"),
                );
                request[TEST_ENV_MEMBER] =
                    test_env_preference(&index.to_string(), Some(refused));
                request
            }),
        ] {
            let case = format!("{case} on the {plane} address");
            let (status, body) =
                call(&router, "CreateProcurementPortalPreference", &request).await;
            assert_eq!(
                status, 400,
                "case {case}: expected the refusal of a value outside the member's \
                 constraints, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                VALIDATION_EXCEPTION,
                "case {case}: expected {VALIDATION_EXCEPTION}, got {body}"
            );
            let message = body
                .get("message")
                .or_else(|| body.get("Message"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                message.contains(WIRE_MEMBER),
                "case {case}: expected the refusal to name {WIRE_MEMBER}, got {message:?}"
            );

            // The refused create stored nothing: the identity it named is still free, so
            // the same identity is created — with an address inside the constraints —
            // rather than conflicting with a preference the refusal left behind.
            request[PRODUCTION_EMAIL_MEMBER] = json!("accepted@example.com");
            request[TEST_ENV_MEMBER] =
                test_env_preference(&index.to_string(), Some("accepted.test@example.com"));
            let (status, accepted) =
                call(&router, "CreateProcurementPortalPreference", &request).await;
            assert_eq!(
                status, 200,
                "case {case}: expected the identity the refusal named to be free, got \
                 {status} {accepted}"
            );
            // And the preference that identity now holds is deleted again, so the next
            // row's pair of requests starts from the same empty registry.
            ok(
                &router,
                "DeleteProcurementPortalPreference",
                &json!({"ProcurementPortalPreferenceArn": arn_of(&accepted)}),
            )
            .await;
        }
    }
}
