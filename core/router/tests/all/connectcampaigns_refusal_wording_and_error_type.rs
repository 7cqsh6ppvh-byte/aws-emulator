// SPDX-License-Identifier: CC0-1.0

//! How BOTH ConnectCampaigns APIs refuse a request: the sentence a missing parameter is
//! refused with, and the FORM their refusals name an error shape in.
//!
//! The two services — ConnectCampaigns v1 and ConnectCampaignsV2 — are one AWS front door
//! behind one signing name, and these two rules are the front door's rather than either
//! crate's:
//!
//! * a parameter a request MUST name for the request it carries, and does not, is refused
//!   with HTTP 400 `ValidationException` carrying the front door's missing-parameter
//!   sentence: fixed text around the NAME of that parameter and nothing else. On the
//!   onboarding plane that requirement is `EncryptionConfig`'s own documentation, which its
//!   shape cannot state — "If enabled, a KMS key id needs to be provided"
//!   (`smithy_query(query="shape", shape="EncryptionConfig")`);
//! * a constraint clause states a VALUE only where the refusal can state the value the
//!   caller sent: a value past a `@length` maximum is longer than any clause quotes, so the
//!   refusal names the member and the requirement alone rather than a shortened rendering of
//!   the value;
//! * every refusal either service answers NAMES the error type of the LAYER that refused
//!   it: a value the WEIGHING layer refused carries the modelled error shape's name and its
//!   clause, while a member the request does not carry never became the operation's input,
//!   so the layer that READS a request answers it with its own error type
//!   (`SerializationException`, the name of no shape either model declares) and no payload
//!   at all. Each service's TAG tier keeps its own wire codes.
//!
//! It is cross-service because an onboarding start is resolved against Amazon Connect's OWN
//! instance registry, so every row gives the account its instance there first, and because
//! the rules are asserted across both Campaigns APIs mounted on one engine, as the
//! assembled emulator mounts them.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;
use service_com_amazonaws_connectcampaigns_amazonconnectcampaignservice::state as v1_state;
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state as v2_state;
use smithy_server_runtime::MultiServiceRouter;

/// The region every row signs for; neither rule depends on it.
const REGION: &str = "us-east-1";

/// The sentence a request that leaves out a parameter it must name is refused with, written
/// out here rather than read back out of either implementation, so this suite pins the
/// wording of the front door both services sit behind. `{parameter}` is where the name of
/// the absent parameter goes — the only part of it that varies.
const MISSING_PARAMETER_WORDING: &str = "Missing required parameter {parameter}.";

/// The parameter an onboarding start leaves out when its encryption is `enabled` and it
/// carries no usable key: `EncryptionConfig$keyArn`, as the API spells a parameter name.
const KEY_ARN_PARAMETER: &str = "KeyArn";

/// The header a restJson1 client resolves a refusal's error shape from.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The error type the layer that READS a request into an operation's input shape refuses it
/// with — the name of no shape either model declares, which is what says the request never
/// reached the operation. Written out here because this test target depends on neither
/// service crate's shared rule (`service_common::serialization_refusal`, where the value
/// lives), so the suites of the two crates pin it against that rule and this one pins what
/// the assembled emulator puts on the wire.
const READING_LAYER_CODE: &str = "SerializationException";

/// `MISSING_PARAMETER_WORDING` naming `parameter`.
fn worded(parameter: &str) -> String {
    MISSING_PARAMETER_WORDING.replace("{parameter}", parameter)
}

/// One of the two ConnectCampaigns APIs: its route prefix, the namespace its model declares
/// its shapes in, and the sentence its own crate composes for a missing parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Api {
    /// ConnectCampaigns v1, whose routes are unprefixed.
    V1,
    /// ConnectCampaignsV2, every route of which lives under `v2`.
    V2,
}

impl Api {
    /// The path `resource` is addressed at on this API.
    fn path(self, resource: &str) -> String {
        match self {
            Api::V1 => resource.to_string(),
            Api::V2 => format!("/v2{resource}"),
        }
    }

    /// The missing-parameter sentence this API's own crate composes for `parameter` — the
    /// one place each of them words that class.
    fn missing_parameter(self, parameter: &str) -> String {
        match self {
            Api::V1 => v1_state::missing_required_parameter_message(parameter),
            Api::V2 => v2_state::missing_required_parameter_message(parameter),
        }
    }

    /// The wire code this API's TAG tier answers a resource ARN that names no campaign
    /// with — the name of no shape either model declares, which is what tells that tier's
    /// refusals from the modelled front door's.
    fn tag_bad_request_code(self) -> &'static str {
        match self {
            Api::V1 => v1_state::TAG_BAD_REQUEST_CODE,
            Api::V2 => v2_state::TAG_BAD_REQUEST_CODE,
        }
    }
}

/// The router under test together with the engine every mounted service shares.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

/// Amazon Connect and both Campaigns APIs mounted on ONE engine, as the assembled emulator
/// mounts them, over a fresh store.
fn mounted() -> Harness {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the core's concern; the authorization header below is a
    // routing signal only.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_connect_amazonconnectservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_connectcampaigns_amazonconnectcampaignservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    Harness { router, engine }
}

/// One answer: its status, the whole `x-amzn-errortype` value it names its error shape in
/// (`""` when it names none), and its parsed JSON body.
struct Answer {
    status: u16,
    error_type: String,
    body: Value,
}

impl Answer {
    /// The `message` member a refusal carries.
    fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("<no message>")
    }

    /// The error shape a client resolves: the error type the header names, which this wire
    /// qualifies with nothing.
    fn shape(&self) -> &str {
        &self.error_type
    }
}

/// Drive one Campaigns request and report what came back.
async fn call(harness: &Harness, method: &str, path: &str, body: &Value) -> Answer {
    let payload = if body.is_null() {
        Bytes::new()
    } else {
        Bytes::from(serde_json::to_vec(body).expect("a test body always serializes"))
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header("host", format!("connect-campaigns.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/connect-campaigns/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed test request");
    let response = harness.router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get(ERROR_TYPE_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Answer {
        status,
        error_type,
        body,
    }
}

/// Give the account the Connect instance `instance` in Amazon Connect's OWN registry inside
/// the shared engine — the registry an onboarding start is resolved against.
///
/// Written through the registration seam the Connect crate exposes rather than over
/// `CreateInstance`, which mints the id it stores while these rows name their own.
fn register_connect_instance(harness: &Harness, instance: &str) {
    assert!(
        connect_state::register_instance(&*harness.engine, REGION, instance),
        "instance {instance:?}: Amazon Connect's registry took no record"
    );
}

/// `StartInstanceOnboardingJob` on `api` for an instance the account's Connect registry
/// holds, so no row is refused for the instance instead of for its encryption config.
async fn start(harness: &Harness, api: Api, instance: &str, encryption_config: &Value) -> Answer {
    register_connect_instance(harness, instance);
    call(
        harness,
        "PUT",
        &api.path(&format!("/connect-instance/{instance}/onboarding")),
        &json!({"encryptionConfig": encryption_config}),
    )
    .await
}

/// The `encryptionConfig` values that enable encryption without naming a usable key: the
/// member absent, the member absent with the one supported `encryptionType` named, and the
/// member present but empty.
fn configs_without_a_key() -> Vec<(&'static str, Value)> {
    vec![
        ("no key at all", json!({"enabled": true})),
        (
            "no key, the supported type named",
            json!({"enabled": true, "encryptionType": "KMS"}),
        ),
        ("an empty key", json!({"enabled": true, "keyArn": ""})),
    ]
}

/// Instance ids both `InstanceId` shapes admit (v1 len 0..256 pattern
/// `^[a-zA-Z0-9_\-.]*$`, V2 len 1..256 pattern `^[-_.a-zA-Z0-9]+$`, from
/// `smithy_query(query="operation", operation="StartInstanceOnboardingJob")` on each
/// model): the uuid form Amazon Connect mints, every admitted punctuation, and the length
/// maximum.
fn instance_ids() -> Vec<(&'static str, String)> {
    vec![
        (
            "the uuid form",
            "7b61d0c2-3a94-4f17-8e52-0d6c91ab3f40".to_string(),
        ),
        ("every admitted punctuation", "A-z_0.9".to_string()),
        ("256 characters (the length maximum)", "i".repeat(256)),
    ]
}

#[tokio::test]
async fn a_start_without_the_key_its_enabled_encryption_needs_names_only_that_parameter() {
    for api in [Api::V1, Api::V2] {
        for (config_case, config) in configs_without_a_key() {
            for (id_case, instance) in instance_ids() {
                let case = format!("{api:?} / {config_case} / {id_case}");
                let harness = mounted();

                let refused = start(&harness, api, &instance, &config).await;
                assert_eq!(
                    refused.status, 400,
                    "case {case:?}: expected HTTP 400, got {} {}",
                    refused.status, refused.body
                );
                assert_eq!(
                    refused.shape(),
                    "ValidationException",
                    "case {case:?}: expected ValidationException, got {:?}",
                    refused.error_type
                );
                assert_eq!(
                    refused.message(),
                    worded(KEY_ARN_PARAMETER),
                    "case {case:?}: expected {:?}, got {}",
                    worded(KEY_ARN_PARAMETER),
                    refused.body
                );
                // Both services word the class in one place each, and the sentence on the
                // wire is that one.
                assert_eq!(
                    refused.message(),
                    api.missing_parameter(KEY_ARN_PARAMETER),
                    "case {case:?}: expected the crate's own sentence, got {}",
                    refused.body
                );
                // Nothing the request carried reaches the sentence; stated for the ids long
                // enough that a fragment of one could not be ordinary prose.
                if instance.len() >= 8 {
                    assert!(
                        !refused.message().contains(instance.as_str()),
                        "case {case:?}: the sentence names no value from the request, got {}",
                        refused.body
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_start_that_names_its_key_is_served_and_names_no_error_shape() {
    // The other side of the same requirement, on both APIs: a request that names the key,
    // and one whose encryption is disabled so no key is required of it, are served — and a
    // served answer names no error shape to qualify.
    let key_arn = "arn:aws:kms:us-east-1:000000000000:key/11111111-2222-3333-4444-555555555555";
    let rows: Vec<(&str, Value)> = vec![
        (
            "enabled with a key",
            json!({"enabled": true, "encryptionType": "KMS", "keyArn": key_arn}),
        ),
        ("disabled with no key", json!({"enabled": false})),
    ];
    for api in [Api::V1, Api::V2] {
        for (row_case, config) in &rows {
            let case = format!("{api:?} / {row_case}");
            let harness = mounted();

            let answer = start(&harness, api, "served-onboarding-instance", config).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the start to be served, got {} {}",
                answer.status, answer.body
            );
            assert!(
                answer.error_type.is_empty(),
                "case {case:?}: a served answer names no error shape, got {:?}",
                answer.error_type
            );
        }
    }
}

/// `EncryptionConfig$keyArn`'s `@length` maximum, as both models declare it
/// (`smithy_query(query="shape", shape="EncryptionConfig")` on each: `keyArn` targets
/// `EncryptionKey`, `@length` max 500).
const KEY_ARN_MAX_LENGTH: usize = 500;

#[tokio::test]
async fn a_key_too_long_to_quote_is_refused_naming_the_member_and_the_bound_alone() {
    // A constraint clause states a value only where the refusal can state the value the
    // caller SENT: a value past the bound is longer than any clause quotes, so the refusal
    // names the member and the requirement and no value — neither the caller's key nor a
    // shortened rendering of it. The rows span the published bound and the first length past
    // it, on both APIs.
    let requirement = format!(
        "1 validation error detected: Value at 'encryptionConfig.keyArn' failed to satisfy \
         constraint: Member must have length less than or equal to {KEY_ARN_MAX_LENGTH}"
    );
    for api in [Api::V1, Api::V2] {
        for (case, length, refused_for_length) in [
            ("the length maximum", KEY_ARN_MAX_LENGTH, false),
            ("one character past it", KEY_ARN_MAX_LENGTH + 1, true),
            ("far past it", KEY_ARN_MAX_LENGTH * 3, true),
        ] {
            let case = format!("{api:?} / {case}");
            let harness = mounted();
            let key = format!("arn:aws:kms:us-east-1:000000000000:key/{}", "k".repeat(length))
                [..length]
                .to_string();

            let answer = start(
                &harness,
                api,
                "over-long-key-instance",
                &json!({"enabled": true, "encryptionType": "KMS", "keyArn": key}),
            )
            .await;
            if !refused_for_length {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: a key of the maximum length is served, got {} {}",
                    answer.status, answer.body
                );
                continue;
            }
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.message(),
                requirement,
                "case {case:?}: expected {requirement:?}, got {}",
                answer.body
            );
            // Neither the key nor any prefix of it reaches the clause.
            assert!(
                !answer.message().contains(&key[..64]),
                "case {case:?}: the clause states no part of the value, got {}",
                answer.body
            );
        }
    }
}

#[test]
fn the_missing_parameter_sentence_is_fixed_around_the_parameter_name() {
    // The one wording each crate composes, over parameter names from the models as the API
    // spells them (`smithy_query(query="operation")` on the operations that declare them) —
    // including ones no request here reaches, so the sentence is pinned as a template and
    // not as one refusal's text, and the two services cannot drift apart on it.
    for (case, parameter) in [
        ("the onboarding key", KEY_ARN_PARAMETER),
        ("the instance id", "ConnectInstanceId"),
        ("the encryption type", "EncryptionType"),
        ("a campaign's name", "Name"),
    ] {
        for api in [Api::V1, Api::V2] {
            assert_eq!(
                api.missing_parameter(parameter),
                worded(parameter),
                "case {case:?} on {api:?}: expected {:?}, got {:?}",
                worded(parameter),
                api.missing_parameter(parameter)
            );
        }
    }
}

/// One refusal of a modelled front door, driven on `api`, with the error shape it is owed.
struct Refusal {
    case: &'static str,
    shape: &'static str,
    answer: Answer,
}

/// A refusal of each class a modelled front door answers on `api`: raised by a handler on
/// the request's own content, raised by the framework's constraint walk, raised on state the
/// request addresses, and raised by an operation on another plane — so the rule is about the
/// front door and not about one operation or one layer.
async fn refusals(api: Api) -> Vec<Refusal> {
    let mut refused = Vec::new();

    let harness = mounted();
    refused.push(Refusal {
        case: "the missing-parameter refusal a handler raises",
        shape: "ValidationException",
        answer: start(
            &harness,
            api,
            "errortype-missing-key",
            &json!({"enabled": true}),
        )
        .await,
    });

    let harness = mounted();
    refused.push(Refusal {
        case: "a required member the request does not carry",
        shape: READING_LAYER_CODE,
        answer: call(
            &harness,
            "PUT",
            &api.path("/connect-instance/errortype-no-config/onboarding"),
            &json!({}),
        )
        .await,
    });

    let harness = mounted();
    refused.push(Refusal {
        case: "a request carrying no body at all",
        shape: READING_LAYER_CODE,
        answer: call(
            &harness,
            "PUT",
            &api.path("/connect-instance/errortype-no-body/onboarding"),
            &Value::Null,
        )
        .await,
    });

    let harness = mounted();
    refused.push(Refusal {
        case: "an instance Amazon Connect's registry does not hold",
        shape: "ResourceNotFoundException",
        answer: call(
            &harness,
            "PUT",
            &api.path("/connect-instance/errortype-absent-instance/onboarding"),
            &json!({"encryptionConfig": {"enabled": false}}),
        )
        .await,
    });

    let harness = mounted();
    refused.push(Refusal {
        case: "a campaign read for an id nothing is stored under",
        shape: "ResourceNotFoundException",
        answer: call(
            &harness,
            "GET",
            &api.path("/campaigns/8f0c3b7e1a4d42f6b9e5c0a7d2341f69"),
            &Value::Null,
        )
        .await,
    });

    refused
}

#[tokio::test]
async fn every_refusal_names_the_error_type_of_the_layer_that_answered_it() {
    for api in [Api::V1, Api::V2] {
        for Refusal {
            case,
            shape,
            answer,
        } in refusals(api).await
        {
            let case = format!("{api:?} / {case}");
            assert!(
                (400..500).contains(&answer.status),
                "case {case:?}: expected a client-error status, got {} {}",
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.shape(),
                shape,
                "case {case:?}: expected the error type {shape:?}, got {:?}",
                answer.error_type
            );
            // A refusal of the READING layer carries no payload either — no error shape in
            // the body and no clause — while the weighing layer's and a handler's carry
            // their sentence.
            if shape == READING_LAYER_CODE {
                assert_eq!(
                    answer.body,
                    json!({}),
                    "case {case:?}: expected the empty document that layer answers with, \
                     got {}",
                    answer.body
                );
            } else {
                assert!(
                    answer.body.get("message").is_some(),
                    "case {case:?}: expected the refusing layer's clause, got {}",
                    answer.body
                );
            }
        }
    }
}

#[tokio::test]
async fn a_refusal_of_the_tag_tier_names_its_own_wire_code() {
    // Each API's TAG tier answers wire codes that are the name of no shape its model
    // declares, and a client tells its refusals from the modelled front door's by exactly
    // that — so they keep the code their own producer wrote, the same split that leaves them
    // the media type their producer announced.
    let not_a_campaign = "arn:aws:connect-campaigns:us-east-1:000000000000:queue/0123456789ab";
    for api in [Api::V1, Api::V2] {
        let harness = mounted();
        let refused = call(
            &harness,
            "GET",
            &api.path(&format!(
                "/tags/{}",
                not_a_campaign.replace(':', "%3A").replace('/', "%2F")
            )),
            &Value::Null,
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_type.as_str()),
            (400, api.tag_bad_request_code()),
            "case {api:?}: expected 400 with the code its own producer wrote, got {} {:?}",
            refused.status,
            refused.error_type
        );
    }
}
