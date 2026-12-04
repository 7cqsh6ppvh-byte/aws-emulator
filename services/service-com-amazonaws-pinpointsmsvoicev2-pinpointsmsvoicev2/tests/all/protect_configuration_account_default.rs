// SPDX-License-Identifier: CC0-1.0

//! The account's default protect configuration, end to end over the wire.
//!
//! Every request goes through [`MultiServiceRouter::dispatch`] as `awsJson1_0` — `POST /`
//! with `X-Amz-Target: PinpointSMSVoiceV2.<Op>` — so these tests exercise routing,
//! deserialization, constraint validation, the handler and serialization, exactly as a real
//! SDK client would reach them.
//!
//! The rule under test is the one the sibling suite `protect_configuration_updates` pins for
//! deletion protection, here for the other documented blocker of
//! `DeleteProtectConfiguration` ("must not be associated as the account default protect
//! configuration"): each blocker is held as state on the stored record, the modelled
//! operation that writes it persists it there — an account holds ONE default protect
//! configuration at a time, so setting one replaces the one that held it — and the one that
//! clears it takes it off again, so the delete weighs the configuration's CURRENT state and
//! a caller that clears the blocker can then delete the resource.
//!
//! Its harness is this suite's own: the sibling suites' helpers are private to their
//! modules, and a test target shares nothing it does not export.

use std::sync::Arc;

use service_com_amazonaws_pinpointsmsvoicev2_pinpointsmsvoicev2 as sms_voice;
use smithy_server_runtime::MultiServiceRouter;

/// The region these tests sign for, so the ARNs under assertion are not the default one.
const REGION: &str = "ap-south-1";

/// The account id every emulated ARN carries, and the account the refusal below names.
const ACCOUNT_ID: &str = emulator_server::EMULATOR_ACCOUNT_ID;

/// One emulator: the shared engine plus a router with only this service mounted.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These tests assert behaviour, not signatures; the emulator verifies signatures
        // itself and a service never checks them.
        router.set_request_authentication(false);
        router.register_service(sms_voice::EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and answer `(http status, parsed JSON body)`.
    async fn call(&self, operation: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("PinpointSMSVoiceV2.{operation}"))
            // The SigV4 credential scope is what routes the request to this service and
            // what names the region its ARNs carry.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sms-voice/aws4_request, \
                     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null)
        };
        (status, parsed)
    }

    /// Call one operation and require HTTP 200, reporting the body when it is not.
    async fn ok(&self, operation: &str, body: serde_json::Value) -> serde_json::Value {
        let (status, parsed) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "{operation}: expected HTTP 200, got {status} with {parsed}"
        );
        parsed
    }

    /// Create one protect configuration and answer `(id, arn)`.
    async fn create(&self, deletion_protection_enabled: bool) -> (String, String) {
        let created = self
            .ok(
                "CreateProtectConfiguration",
                serde_json::json!({"DeletionProtectionEnabled": deletion_protection_enabled}),
            )
            .await;
        assert_eq!(
            created.get("AccountDefault"),
            Some(&serde_json::json!(false)),
            "a fresh configuration is not the account default one, got {created}"
        );
        (
            member(&created, "ProtectConfigurationId"),
            member(&created, "ProtectConfigurationArn"),
        )
    }

    /// Make one configuration the account default, answering the whole response.
    async fn set_default(&self, named: &str) -> serde_json::Value {
        self.ok(
            "SetAccountDefaultProtectConfiguration",
            serde_json::json!({"ProtectConfigurationId": named}),
        )
        .await
    }

    /// The `AccountDefault` flag one stored configuration reports, as the selecting describe
    /// answers it.
    async fn described_account_default(&self, id: &str) -> bool {
        let described = self
            .ok(
                "DescribeProtectConfigurations",
                serde_json::json!({"ProtectConfigurationIds": [id]}),
            )
            .await;
        let record = described
            .get("ProtectConfigurations")
            .and_then(serde_json::Value::as_array)
            .and_then(|entries| entries.first())
            .cloned()
            .unwrap_or_else(|| panic!("expected a stored protect configuration in {described}"));
        flag(&record, "AccountDefault")
    }

    /// Every configuration the account reports as its default, by id — a list, so "exactly
    /// one at a time" is asserted rather than assumed. The filter name is the model's
    /// `ProtectConfigurationFilterName` enum value `account-default`
    /// (`smithy_query(query="shape",shape="ProtectConfigurationFilterName")`).
    async fn defaults_by_filter(&self) -> Vec<String> {
        let described = self
            .ok(
                "DescribeProtectConfigurations",
                serde_json::json!({
                    "Filters": [{"Name": "account-default", "Values": ["true"]}],
                }),
            )
            .await;
        let mut ids: Vec<String> = described
            .get("ProtectConfigurations")
            .and_then(serde_json::Value::as_array)
            .map(|records| {
                records
                    .iter()
                    .map(|record| member(record, "ProtectConfigurationId"))
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        ids
    }
}

/// A string member of a response body.
fn member(body: &serde_json::Value, name: &str) -> String {
    body.get(name)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("expected a string member {name} in {body}"))
        .to_string()
}

/// A boolean member of a response body.
fn flag(body: &serde_json::Value, name: &str) -> bool {
    body.get(name)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or_else(|| panic!("expected a boolean member {name} in {body}"))
}

/// The wire error code of a failed call (`__type`, with any namespace prefix dropped).
fn error_code(body: &serde_json::Value) -> String {
    let raw = body
        .get("__type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// Setting the account default persists it onto the stored record and replaces the one that
/// held it, so the account reports exactly one default at a time.
///
/// The rows differ along what the rule generalises over: how many configurations the account
/// holds, which of them the request names, whether it names it by id or by ARN, and whether
/// the one named already held the default.
#[tokio::test]
async fn setting_the_account_default_replaces_the_one_that_held_it() {
    // (case, how many configurations the account holds, the indexes set as the default in
    // order, name the configuration by its ARN rather than its id).
    let cases: &[(&str, usize, &[usize], bool)] = &[
        ("one configuration/by id", 1, &[0], false),
        ("one configuration/by arn", 1, &[0], true),
        ("one configuration/set twice", 1, &[0, 0], false),
        ("three configurations/first then last", 3, &[0, 2], false),
        ("three configurations/every one in turn", 3, &[0, 1, 2, 1], true),
        ("five configurations/middle then first", 5, &[2, 0], false),
    ];

    for (case, held, order, by_arn) in cases {
        let emulator = Emulator::new();
        let mut configurations: Vec<(String, String)> = Vec::new();
        for _ in 0..*held {
            configurations.push(emulator.create(false).await);
        }
        assert!(
            emulator.defaults_by_filter().await.is_empty(),
            "case {case:?}: an account holds no default until one is set"
        );

        for index in order.iter().copied() {
            let (id, arn) = &configurations[index];
            let named = if *by_arn { arn } else { id };
            let answered = emulator.set_default(named).await;
            assert_eq!(
                (
                    member(&answered, "DefaultProtectConfigurationId"),
                    member(&answered, "DefaultProtectConfigurationArn"),
                ),
                (id.clone(), arn.clone()),
                "case {case:?} index {index}: the response reports the configuration that is \
                 now the default, got {answered}"
            );

            // The round trip: every read of the stored records reports the flag the set
            // persisted, and ONE account default at a time means the others lost it.
            assert_eq!(
                emulator.defaults_by_filter().await,
                vec![id.clone()],
                "case {case:?} index {index}: exactly the configuration just set is the \
                 account default"
            );
            for (other_index, (other_id, _)) in configurations.iter().enumerate() {
                let reported = emulator.described_account_default(other_id).await;
                assert_eq!(
                    reported,
                    other_index == index,
                    "case {case:?} index {index}: configuration {other_index} reports \
                     AccountDefault {reported}"
                );
            }
        }
    }
}

/// The account default blocks the delete of the configuration holding it, and clearing the
/// default — however it is cleared — makes that configuration deletable.
///
/// The rows differ along how the blocker goes away: the operation that removes the account
/// default outright, and a set that moves the default onto another configuration.
#[tokio::test]
async fn the_account_default_refuses_its_delete_until_the_default_moves_away() {
    // (case, clear the default by moving it onto a second configuration rather than by
    // removing it).
    let cases: &[(&str, bool)] = &[
        ("the default is removed", false),
        ("the default moves to another configuration", true),
    ];

    for (case, move_it) in cases {
        let emulator = Emulator::new();
        let (id, arn) = emulator.create(false).await;
        let second = if *move_it {
            Some(emulator.create(false).await)
        } else {
            None
        };
        emulator.set_default(&id).await;

        // While it is the account default, the delete is refused with the documented
        // reason, in either form the request may name the resource, and the refusal writes
        // nothing.
        for named in [&id, &arn] {
            let (status, body) = emulator
                .call(
                    "DeleteProtectConfiguration",
                    serde_json::json!({"ProtectConfigurationId": named}),
                )
                .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ConflictException"),
                "case {case:?} named by {named}: the account default refuses its delete, got \
                 {status} with {body}"
            );
            assert_eq!(
                (
                    member(&body, "Message"),
                    member(&body, "Reason"),
                    member(&body, "ResourceType"),
                    member(&body, "ResourceId"),
                ),
                (
                    format!(
                        "Conflict Occurred - \
                         Reason=\"PROTECT_CONFIGURATION_IS_ACCOUNT_DEFAULT\" \
                         ResourceType=\"protect-configuration\" ResourceId=\"{id}\""
                    ),
                    "PROTECT_CONFIGURATION_IS_ACCOUNT_DEFAULT".to_string(),
                    "protect-configuration".to_string(),
                    id.clone(),
                ),
                "case {case:?} named by {named}: the conflict restates its own members, got \
                 {body}"
            );
            assert!(
                emulator.described_account_default(&id).await,
                "case {case:?} named by {named}: a refused delete leaves the record as it was"
            );
        }

        // Clearing the blocker: either way, the configuration stops being the default and
        // the one that the account holds afterwards is what the set left.
        if let Some((second_id, _)) = &second {
            emulator.set_default(second_id).await;
            assert_eq!(
                emulator.defaults_by_filter().await,
                vec![second_id.clone()],
                "case {case:?}: the default moved to the second configuration"
            );
        } else {
            let removed = emulator
                .ok(
                    "DeleteAccountDefaultProtectConfiguration",
                    serde_json::json!({}),
                )
                .await;
            assert_eq!(
                (
                    member(&removed, "DefaultProtectConfigurationId"),
                    member(&removed, "DefaultProtectConfigurationArn"),
                ),
                (id.clone(), arn.clone()),
                "case {case:?}: the removal reports the configuration that held the default, \
                 got {removed}"
            );
            assert!(
                emulator.defaults_by_filter().await.is_empty(),
                "case {case:?}: the account holds no default afterwards"
            );
        }
        assert!(
            !emulator.described_account_default(&id).await,
            "case {case:?}: the configuration is no longer the account default"
        );

        // The blocker is gone, so the delete the account default refused is now served.
        let deleted = emulator
            .ok(
                "DeleteProtectConfiguration",
                serde_json::json!({"ProtectConfigurationId": id}),
            )
            .await;
        assert_eq!(
            (
                member(&deleted, "ProtectConfigurationId"),
                flag(&deleted, "AccountDefault"),
                flag(&deleted, "DeletionProtectionEnabled"),
            ),
            (id.clone(), false, false),
            "case {case:?}: the delete reports the record it removed, got {deleted}"
        );
        let (status, body) = emulator
            .call(
                "DescribeProtectConfigurations",
                serde_json::json!({"ProtectConfigurationIds": [id.clone()]}),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: the deleted configuration is gone, got {status} with {body}"
        );
    }
}

/// Removing the account default is about the account, not about a request member: with no
/// default held there is nothing to report, so the call is the modelled not-found — before
/// any default was ever set and again after the one that was set is removed.
#[tokio::test]
async fn removing_an_account_default_the_account_does_not_hold_is_not_found() {
    let emulator = Emulator::new();
    // A stored configuration throughout, so the refusals are about the account holding no
    // default rather than about an empty store.
    let (id, _) = emulator.create(false).await;

    let expect_not_found = |case: &'static str, status: u16, body: serde_json::Value| {
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: expected the modelled not-found, got {status} with {body}"
        );
        assert_eq!(
            (
                member(&body, "Message"),
                member(&body, "ResourceType"),
                member(&body, "ResourceId"),
            ),
            (
                format!(
                    "Resource Not Found - ResourceType=\"account\" ResourceId=\"{ACCOUNT_ID}\""
                ),
                "account".to_string(),
                ACCOUNT_ID.to_string(),
            ),
            "case {case:?}: the refusal names the account whose default is missing, got {body}"
        );
    };

    let (status, body) = emulator
        .call(
            "DeleteAccountDefaultProtectConfiguration",
            serde_json::json!({}),
        )
        .await;
    expect_not_found("no default was ever set", status, body);

    // Set one, remove it, and the next removal is the same refusal: removing is not
    // idempotent, because the second call has nothing to report.
    emulator.set_default(&id).await;
    emulator
        .ok(
            "DeleteAccountDefaultProtectConfiguration",
            serde_json::json!({}),
        )
        .await;
    let (status, body) = emulator
        .call(
            "DeleteAccountDefaultProtectConfiguration",
            serde_json::json!({}),
        )
        .await;
    expect_not_found("the default was already removed", status, body);

    // The configuration itself is untouched by any of it.
    assert!(
        !emulator.described_account_default(&id).await,
        "the configuration is still stored and is not the account default"
    );
}

/// A set that names no stored configuration is the modelled not-found, in both forms the
/// input member accepts, and it changes nothing the account holds.
#[tokio::test]
async fn an_unknown_configuration_cannot_become_the_account_default() {
    let emulator = Emulator::new();
    let (held, _) = emulator.create(false).await;
    emulator.set_default(&held).await;

    // Within `ProtectConfigurationIdOrArn` (len 1..256, `^[A-Za-z0-9_:/-]+$`) but naming
    // nothing the account holds, as a bare id and as the ARN form of the same id.
    let absent = "protect-configuration-ffffffffffffffffffffffffffffffff";
    let named = [
        absent.to_string(),
        format!("arn:aws:sms-voice:{REGION}:{ACCOUNT_ID}:protect-configuration/{absent}"),
    ];
    for name in &named {
        let (status, body) = emulator
            .call(
                "SetAccountDefaultProtectConfiguration",
                serde_json::json!({"ProtectConfigurationId": name}),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "case {name}: expected the modelled not-found, got {status} with {body}"
        );
        assert_eq!(
            (
                member(&body, "Message"),
                member(&body, "ResourceType"),
                member(&body, "ResourceId"),
            ),
            (
                format!(
                    "Resource Not Found - ResourceType=\"protect-configuration\" \
                     ResourceId=\"{absent}\""
                ),
                "protect-configuration".to_string(),
                absent.to_string(),
            ),
            "case {name}: the refusal names the configuration the request named, got {body}"
        );
        assert_eq!(
            emulator.defaults_by_filter().await,
            vec![held.clone()],
            "case {name}: a refused set leaves the account default where it was"
        );
    }
}
