// SPDX-License-Identifier: CC0-1.0

//! How the one-time passcode pair ADMITS a request: which values of each request
//! parameter it serves, and the sentence it refuses the rest with.
//!
//! Every case drives the real restJson1 wire through the `MultiServiceRouter` the
//! production front door uses, so routing, deserialization, the admission step, the
//! handler and the HTTP status are all exercised. The suite mounts its own router over
//! its own shared engine, the way the sibling suites do.
//!
//! The rules under test, each asserted over a SET of inputs rather than one request:
//!
//! * a numeric OTP parameter is served only inside the range this service publishes for
//!   it, and a value outside it is refused 400 `BadRequestException` with that
//!   parameter's FIXED sentence — which names the parameter and the two bounds and never
//!   the value the request sent;
//! * a `ReferenceId` is served only at a length a challenge can be held under, on the
//!   send and on the verification alike, and any other length is refused with the fixed
//!   length sentence;
//! * a required member nothing was supplied for — absent from the body, or supplied with
//!   nothing in it — is refused as that member being required, whether the framework
//!   found it while reading the request or the handler found it afterwards;
//! * a `Channel`, a `BrandName` and a `Language` outside what this service sends an OTP
//!   over, substitutes into a message body and words one in are refused with their own
//!   fixed sentences;
//! * every refusal names `BadRequestException` in its `__type` and its
//!   `x-amzn-errortype` header, carries its text in the `Message` member this model
//!   declares, and stores nothing: a refused send mints no challenge.

use std::sync::Arc;
use std::time::SystemTime;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use service_com_amazonaws_pinpoint_pinpoint::state::otp_parameters;
use service_com_amazonaws_pinpointsmsvoicev2_pinpointsmsvoicev2 as sms_voice;
use smithy_server_runtime::MultiServiceRouter;

/// The region every case in this suite signs for.
const REGION: &str = "us-east-1";

/// The origination identity every send in this suite is sent from, leased to the account
/// before the send so a well-formed send has a number behind it.
const ORIGINATION_NUMBER: &str = "+15550000000";

/// The identifier the lease of [`ORIGINATION_NUMBER`] is held under.
const ORIGINATION_ID: &str = "phone-0000000000000000000000000000002a";

/// The destination every send in this suite addresses.
const DESTINATION: &str = "+15551230000";

/// The error shape every refusal of a malformed OTP request names.
const BAD_REQUEST: &str = "BadRequestException";

/// A mounted emulator holding one shared engine, exactly as the router builds it.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite signs nothing: it asserts service behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_pinpoint_pinpoint::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router, engine }
    }

    /// Dispatch one request and return the status, the `x-amzn-errortype` header and the
    /// parsed JSON body (`Value::Null` for an empty body).
    async fn call(&self, uri: &str, body: Value) -> Answer {
        let payload = Bytes::from(serde_json::to_vec(&body).expect("a test body serializes"));
        let request = ::http::Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            // The routing key: Pinpoint's sigv4 signing name is `mobiletargeting`.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/mobiletargeting/aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .body(payload)
            .expect("a well-formed test request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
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

    /// Create one application and return its minted id.
    async fn create_app(&self, name: &str) -> String {
        let answered = self.call("/v1/apps", json!({"Name": name})).await;
        assert_eq!(
            answered.status, 201,
            "CreateApp must answer 201, got {:?}",
            answered.body
        );
        answered.body["Id"]
            .as_str()
            .expect("CreateApp answers with the minted Id")
            .to_string()
    }

    /// `SendOTPMessage`: the request parameters are the whole payload.
    async fn send_otp(&self, app: &str, parameters: Value) -> Answer {
        self.call(&format!("/v1/apps/{app}/otp"), parameters).await
    }

    /// `VerifyOTPMessage`: the request parameters are the whole payload.
    async fn verify_otp(&self, app: &str, parameters: Value) -> Answer {
        self.call(&format!("/v1/apps/{app}/verify-otp"), parameters)
            .await
    }

    /// Lease one phone number to the account, so a send naming it as its
    /// `OriginationIdentity` has a number behind it. The account's origination identities
    /// belong to the SMS and voice API, so the lease is written into that service's own
    /// store, exactly as the sibling OTP suite does it.
    fn lease_origination_identity(&self, id: &str, number: &str) {
        let arn = format!("arn:aws:sms-voice:{REGION}:000000000000:phone-number/{id}");
        let store = sms_voice::state::service_state(&*self.engine)
            .expect("the shared engine holds the SMS and voice store");
        let mut guard = store.lock();
        guard.phone_numbers.insert(
            id.to_string(),
            sms_voice::state::PhoneNumberRecord {
                id: id.to_string(),
                arn,
                phone_number: number.to_string(),
                status: "ACTIVE".to_string(),
                iso_country_code: "US".to_string(),
                message_type: "TRANSACTIONAL".to_string(),
                number_capabilities: vec!["SMS".to_string()],
                number_type: "LONG_CODE".to_string(),
                monthly_leasing_price: "0.00".to_string(),
                two_way_enabled: false,
                two_way_channel_arn: None,
                two_way_channel_role: None,
                self_managed_opt_outs_enabled: false,
                opt_out_list_name: "Default".to_string(),
                international_sending_enabled: false,
                deletion_protection_enabled: false,
                pool_id: None,
                registration_id: None,
                tags: Vec::new(),
                created_timestamp: SystemTime::now(),
            },
        );
    }

    /// How many live challenges the application holds — what a refused send must leave
    /// untouched.
    fn challenge_count(&self, app: &str) -> usize {
        let store = service_com_amazonaws_pinpoint_pinpoint::state::service_state(&*self.engine)
            .expect("the shared engine holds this service's state");
        let guard = store.lock();
        guard.apps.get(app).map_or(0, |stored| stored.otps.len())
    }
}

/// One answer off the wire, as every case in this suite reads it.
struct Answer {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Answer {
    /// The modelled error code this answer names in its body (`__type`).
    fn code(&self) -> &str {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or("<no __type>")
    }

    /// The text this answer carries in the `Message` member every exception shape of
    /// this model declares.
    fn message(&self) -> &str {
        self.body
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or("<no Message>")
    }
}

/// Assert `answered` is this service's refusal of a malformed OTP request, worded
/// `expected`: the status, the code in the body, the code in the header and the text,
/// which together are what a client branches on.
fn assert_refused(case: &str, answered: &Answer, expected: &str) {
    assert_eq!(
        (
            answered.status,
            answered.code(),
            answered.error_type.as_deref(),
            answered.message(),
        ),
        (400, BAD_REQUEST, Some(BAD_REQUEST), expected),
        "case {case:?}: expected 400 {BAD_REQUEST} {expected:?}, got {:?}",
        answered.body
    );
}

/// The request parameters a well-formed send carries, before the row under test replaces
/// one of them.
fn base_send(reference_id: &str) -> Map<String, Value> {
    let mut parameters = Map::new();
    parameters.insert("BrandName".to_string(), json!("Example Corp"));
    parameters.insert("Channel".to_string(), json!("SMS"));
    parameters.insert("DestinationIdentity".to_string(), json!(DESTINATION));
    parameters.insert("OriginationIdentity".to_string(), json!(ORIGINATION_NUMBER));
    parameters.insert("ReferenceId".to_string(), json!(reference_id));
    parameters
}

/// A well-formed send whose `member` carries `value` instead.
fn send_with(reference_id: &str, member: &str, value: Value) -> Value {
    let mut parameters = base_send(reference_id);
    parameters.insert(member.to_string(), value);
    Value::Object(parameters)
}

/// The request parameters a well-formed verification carries, before the row under test
/// replaces one of them.
fn base_verify(reference_id: &str) -> Map<String, Value> {
    let mut parameters = Map::new();
    parameters.insert("DestinationIdentity".to_string(), json!(DESTINATION));
    parameters.insert("Otp".to_string(), json!("123456"));
    parameters.insert("ReferenceId".to_string(), json!(reference_id));
    parameters
}

/// A string of `length` characters, for a length-bound row.
fn text_of(length: usize) -> String {
    "r".repeat(length)
}

/// An emulator holding one application that can send, for the tables below.
async fn emulator_with_app(name: &str) -> (Emulator, String) {
    let emulator = Emulator::new();
    let app = emulator.create_app(name).await;
    emulator.lease_origination_identity(ORIGINATION_ID, ORIGINATION_NUMBER);
    (emulator, app)
}

#[tokio::test]
async fn a_code_length_is_served_only_inside_the_published_range() {
    let (emulator, app) = emulator_with_app("otp-code-length").await;
    let min = otp_parameters::MIN_CODE_LENGTH;
    let max = otp_parameters::MAX_CODE_LENGTH;
    let asked = |length: usize| i64::try_from(length).expect("a code length fits an i64");
    let refusal = otp_parameters::out_of_range_message("CodeLength", min, max);

    // Each published bound, a value inside the range, one past each bound, and the
    // values no length can be at all.
    let served: &[i64] = &[asked(min), asked(min) + 1, asked(max) - 1, asked(max)];
    let refused: &[i64] = &[0, -1, asked(min) - 1, asked(max) + 1, 64, 1_000_000];

    for length in served {
        let reference = format!("code-length-{length}");
        let answered = emulator
            .send_otp(&app, send_with(&reference, "CodeLength", json!(length)))
            .await;
        assert_eq!(
            answered.status, 200,
            "case {length}: a length inside {min}..={max} must be served, got {:?}",
            answered.body
        );
    }

    let before = emulator.challenge_count(&app);
    for length in refused {
        let reference = format!("code-length-{length}");
        let answered = emulator
            .send_otp(&app, send_with(&reference, "CodeLength", json!(length)))
            .await;
        assert_refused(&format!("CodeLength {length}"), &answered, &refusal);
    }
    assert_eq!(
        emulator.challenge_count(&app),
        before,
        "a refused send must mint no challenge"
    );
}

#[tokio::test]
async fn an_attempt_budget_is_served_only_inside_the_published_range() {
    let (emulator, app) = emulator_with_app("otp-attempts-range").await;
    let min = i64::from(otp_parameters::MIN_ALLOWED_ATTEMPTS);
    let max = i64::from(otp_parameters::MAX_ALLOWED_ATTEMPTS);
    let refusal = otp_parameters::out_of_range_message(
        "AllowedAttempts",
        otp_parameters::MIN_ALLOWED_ATTEMPTS,
        otp_parameters::MAX_ALLOWED_ATTEMPTS,
    );

    for attempts in [min, min + 1, max - 1, max] {
        let reference = format!("attempts-{attempts}");
        let answered = emulator
            .send_otp(
                &app,
                send_with(&reference, "AllowedAttempts", json!(attempts)),
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "case {attempts}: a budget inside {min}..={max} must be served, got {:?}",
            answered.body
        );
    }

    for attempts in [0, -1, min - 1, max + 1, 100] {
        let reference = format!("attempts-{attempts}");
        let answered = emulator
            .send_otp(
                &app,
                send_with(&reference, "AllowedAttempts", json!(attempts)),
            )
            .await;
        assert_refused(&format!("AllowedAttempts {attempts}"), &answered, &refusal);
    }
}

#[tokio::test]
async fn a_validity_period_is_served_only_inside_the_published_range() {
    let (emulator, app) = emulator_with_app("otp-validity-range").await;
    let min = i64::from(otp_parameters::MIN_VALIDITY_PERIOD_MINUTES);
    let max = i64::from(otp_parameters::MAX_VALIDITY_PERIOD_MINUTES);
    let refusal = otp_parameters::out_of_range_message(
        "ValidityPeriod",
        otp_parameters::MIN_VALIDITY_PERIOD_MINUTES,
        otp_parameters::MAX_VALIDITY_PERIOD_MINUTES,
    );

    for minutes in [min, min + 1, max - 1, max] {
        let reference = format!("validity-{minutes}");
        let answered = emulator
            .send_otp(
                &app,
                send_with(&reference, "ValidityPeriod", json!(minutes)),
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "case {minutes}: a period inside {min}..={max} must be served, got {:?}",
            answered.body
        );
    }

    for minutes in [0, -5, min - 1, max + 1, 1_440] {
        let reference = format!("validity-{minutes}");
        let answered = emulator
            .send_otp(
                &app,
                send_with(&reference, "ValidityPeriod", json!(minutes)),
            )
            .await;
        assert_refused(&format!("ValidityPeriod {minutes}"), &answered, &refusal);
    }
}

#[tokio::test]
async fn a_parameter_the_request_leaves_out_takes_this_services_default() {
    let (emulator, app) = emulator_with_app("otp-defaults").await;

    // Each optional parameter left out, one at a time and all at once: the default this
    // service holds for it is inside the range above, so the send is served.
    for (case, parameters) in [
        ("every optional parameter left out", base_send("default-all")),
        ("no CodeLength", {
            let mut parameters = base_send("default-code-length");
            parameters.insert("AllowedAttempts".to_string(), json!(3));
            parameters.insert("ValidityPeriod".to_string(), json!(10));
            parameters
        }),
        ("no AllowedAttempts", {
            let mut parameters = base_send("default-attempts");
            parameters.insert("CodeLength".to_string(), json!(7));
            parameters.insert("ValidityPeriod".to_string(), json!(10));
            parameters
        }),
        ("no ValidityPeriod", {
            let mut parameters = base_send("default-validity");
            parameters.insert("CodeLength".to_string(), json!(7));
            parameters.insert("AllowedAttempts".to_string(), json!(3));
            parameters
        }),
    ] {
        let answered = emulator.send_otp(&app, Value::Object(parameters)).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected 200, got {:?}",
            answered.body
        );
    }
}

#[tokio::test]
async fn a_reference_id_is_served_only_at_a_length_a_challenge_can_be_held_under() {
    let (emulator, app) = emulator_with_app("otp-reference-length").await;
    let min = otp_parameters::MIN_REFERENCE_ID_LENGTH;
    let max = otp_parameters::MAX_REFERENCE_ID_LENGTH;
    let refusal = otp_parameters::length_out_of_range_message("ReferenceId", min, max);

    // The same bound admits the reference on BOTH operations, so every row is sent to
    // each: the send that mints the challenge and the verification that looks one up.
    for length in [min, min + 1, max - 1, max] {
        let reference = text_of(length);
        let sent = emulator
            .send_otp(&app, send_with(&reference, "CodeLength", json!(6)))
            .await;
        assert_eq!(
            sent.status, 200,
            "case length {length}: the send must serve a reference of that length, got {:?}",
            sent.body
        );
        let mut parameters = base_verify(&reference);
        parameters.insert("Otp".to_string(), json!("000000"));
        let verified = emulator.verify_otp(&app, Value::Object(parameters)).await;
        assert_eq!(
            verified.status, 200,
            "case length {length}: the verification must serve it too, got {:?}",
            verified.body
        );
    }

    let before = emulator.challenge_count(&app);
    for length in [max + 1, max + 10, 200] {
        let reference = text_of(length);
        let sent = emulator
            .send_otp(&app, send_with(&reference, "CodeLength", json!(6)))
            .await;
        assert_refused(&format!("send, reference of {length}"), &sent, &refusal);
        let verified = emulator
            .verify_otp(&app, Value::Object(base_verify(&reference)))
            .await;
        assert_refused(
            &format!("verify, reference of {length}"),
            &verified,
            &refusal,
        );
    }
    assert_eq!(
        emulator.challenge_count(&app),
        before,
        "a refused send must mint no challenge"
    );
}

#[tokio::test]
async fn a_required_member_nothing_was_supplied_for_is_refused_as_required() {
    let (emulator, app) = emulator_with_app("otp-required-members").await;

    // Each required member of each operation, left out of the body entirely (which the
    // framework finds while READING the request) and supplied with nothing in it (which
    // the handler finds afterwards): the two are one fault to a caller, so they are
    // worded the same way.
    let send_members = ["Channel", "DestinationIdentity", "OriginationIdentity"];
    let verify_members = ["DestinationIdentity", "Otp", "ReferenceId"];

    let before = emulator.challenge_count(&app);
    for member in send_members {
        let expected = otp_parameters::required_value_message(member);
        let mut absent = base_send("required-absent");
        absent.remove(member);
        let answered = emulator.send_otp(&app, Value::Object(absent)).await;
        assert_refused(&format!("send without {member}"), &answered, &expected);

        for (case, value) in [("empty", json!("")), ("whitespace", json!("   "))] {
            let answered = emulator
                .send_otp(&app, send_with("required-blank", member, value))
                .await;
            assert_refused(
                &format!("send with {case} {member}"),
                &answered,
                &expected,
            );
        }
    }
    assert_eq!(
        emulator.challenge_count(&app),
        before,
        "a refused send must mint no challenge"
    );

    for member in verify_members {
        let expected = otp_parameters::required_value_message(member);
        let mut absent = base_verify("required-absent");
        absent.remove(member);
        let answered = emulator.verify_otp(&app, Value::Object(absent)).await;
        assert_refused(&format!("verify without {member}"), &answered, &expected);

        for (case, value) in [("empty", json!("")), ("whitespace", json!("   "))] {
            let mut blank = base_verify("required-blank");
            blank.insert(member.to_string(), value);
            let answered = emulator.verify_otp(&app, Value::Object(blank)).await;
            assert_refused(
                &format!("verify with {case} {member}"),
                &answered,
                &expected,
            );
        }
    }
}

#[tokio::test]
async fn only_the_channel_an_otp_is_sent_over_is_served() {
    let (emulator, app) = emulator_with_app("otp-channel").await;
    let expected = format!("Unsupported channel. Valid channels are: [{}]", "SMS");

    // The channel this service sends an OTP over, in each casing, against channels this
    // service's other sends do use and a value that names no channel at all.
    for channel in ["SMS", "sms", "Sms"] {
        let answered = emulator
            .send_otp(&app, send_with("channel-ok", "Channel", json!(channel)))
            .await;
        assert_eq!(
            answered.status, 200,
            "case {channel:?}: the SMS channel must be served, got {:?}",
            answered.body
        );
    }

    for channel in ["EMAIL", "VOICE", "GCM", "APNS", "CUSTOM", "SMSS"] {
        let answered = emulator
            .send_otp(&app, send_with("channel-bad", "Channel", json!(channel)))
            .await;
        assert_refused(&format!("Channel {channel:?}"), &answered, &expected);
    }
}

#[tokio::test]
async fn a_brand_name_is_served_only_at_a_length_a_message_body_can_name() {
    let (emulator, app) = emulator_with_app("otp-brand-name").await;
    let min = otp_parameters::MIN_BRAND_NAME_LENGTH;
    let max = otp_parameters::MAX_BRAND_NAME_LENGTH;
    let expected = format!(
        "BrandName length must be between {min} and {max} characters, and contain at least {} non-whitespace character.",
        otp_parameters::MIN_BRAND_NAME_NON_WHITESPACE
    );

    // A name at each bound, one inside, and a name the request did not supply at all —
    // the model lets a client leave this member out, so a send without one is served.
    for (case, parameters) in [
        ("the shortest name", send_with("brand-min", "BrandName", json!(text_of(min)))),
        ("a name inside the range", send_with("brand-mid", "BrandName", json!(text_of(min + 1)))),
        ("the longest name", send_with("brand-max", "BrandName", json!(text_of(max)))),
        ("a name with inner whitespace", send_with("brand-space", "BrandName", json!("a b"))),
        ("no name at all", {
            let mut parameters = base_send("brand-absent");
            parameters.remove("BrandName");
            Value::Object(parameters)
        }),
    ] {
        let answered = emulator.send_otp(&app, parameters).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected 200, got {:?}",
            answered.body
        );
    }

    for (case, value) in [
        ("one character short", json!(text_of(min - 1))),
        ("one character past the ceiling", json!(text_of(max + 1))),
        ("far past the ceiling", json!(text_of(max * 4))),
        ("padded out with whitespace", json!("  ")),
        ("one readable character in a padded name", json!(" a ")),
        ("nothing at all", json!("")),
    ] {
        let answered = emulator
            .send_otp(&app, send_with("brand-bad", "BrandName", value))
            .await;
        assert_refused(case, &answered, &expected);
    }
}

#[tokio::test]
async fn only_a_language_this_service_words_an_otp_in_is_served() {
    let (emulator, app) = emulator_with_app("otp-language").await;
    let expected = format!(
        "Invalid Language. Please specify a language from [{}].",
        otp_parameters::OTP_LANGUAGES.join(", ")
    );

    // Every language the service lists, so the catalog is asserted whole rather than on
    // the one entry a recording happened to carry.
    for language in otp_parameters::OTP_LANGUAGES {
        let answered = emulator
            .send_otp(
                &app,
                send_with(&format!("language-{language}"), "Language", json!(language)),
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "case {language:?}: a listed language must be served, got {:?}",
            answered.body
        );
    }

    // A language of the right shape that is not listed, one listed in another casing, a
    // bare language without its region, and nothing at all.
    for language in ["en-AU", "de-CH", "EN-US", "en_US", "en", "", "klingon"] {
        let answered = emulator
            .send_otp(&app, send_with("language-bad", "Language", json!(language)))
            .await;
        assert_refused(&format!("Language {language:?}"), &answered, &expected);
    }
}

#[tokio::test]
async fn a_refusal_carries_its_text_in_the_member_this_model_declares() {
    let (emulator, app) = emulator_with_app("otp-error-envelope").await;

    // One refusal the framework raised while reading the request (an absent required
    // member) and one the handler raised afterwards (a value outside a published range):
    // both are this model's own error shape, so both carry their text in `Message` and
    // name that shape in the header an SDK resolves the shape from.
    let mut absent = base_verify("envelope");
    absent.remove("DestinationIdentity");
    let framework = emulator.verify_otp(&app, Value::Object(absent)).await;
    let handler = emulator
        .send_otp(&app, send_with("envelope", "CodeLength", json!(1)))
        .await;

    for (case, answered) in [("read", &framework), ("handled", &handler)] {
        assert_eq!(
            (answered.status, answered.code(), answered.error_type.as_deref()),
            (400, BAD_REQUEST, Some(BAD_REQUEST)),
            "case {case:?}: expected a 400 naming {BAD_REQUEST}, got {:?}",
            answered.body
        );
        assert!(
            answered.body.get("message").is_none(),
            "case {case:?}: the text must travel in ONE member, got {:?}",
            answered.body
        );
        assert!(
            !answered.message().is_empty() && answered.message() != "<no Message>",
            "case {case:?}: the refusal must carry its text in Message, got {:?}",
            answered.body
        );
        assert!(
            answered
                .body
                .get("RequestID")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty()),
            "case {case:?}: the refusal must name the request it answers, got {:?}",
            answered.body
        );
    }
}
