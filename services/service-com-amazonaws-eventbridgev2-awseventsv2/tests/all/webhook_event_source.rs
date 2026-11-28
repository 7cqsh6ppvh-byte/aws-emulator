// SPDX-License-Identifier: CC0-1.0

//! The WEBHOOK EventSource: the credential it keeps in AWS Secrets Manager, what a read of
//! it reports, and the configurations the model refuses.
//!
//! RULE 1 — a webhook EventSource's credential is a resource of AWS SECRETS MANAGER. Every
//! member that carries one documents it ("EventBridge stores the token only in AWS Secrets
//! Manager and never returns it, including from DescribeEventSource",
//! `smithy_query(query="shape", shape="WebhookStaticTokenAuthConfiguration")`), and
//! `WebhookDetails$SecretArn` is "The ARN of the AWS Secrets Manager secret, in your
//! account, that holds the secret". So a create reports the ARN of a secret that service
//! really holds, the credential is readable THERE and nowhere else, and no read of the
//! EventSource returns it. A value this service supplied and no secret held would leave the
//! caller believing a provider could authenticate with it.
//!
//! RULE 2 — a webhook configuration is held to the rules its own members document: the role
//! belongs to the calling account, the header a credential travels in is not one an HTTP
//! intermediary may rewrite, an HTTP Basic credential is stated whole or not at all, an
//! HMAC configuration states the headers its `SignedMessageComposition` needs, and
//! `MetadataHttpHeaders` is a set of at most twenty names none of which carries a credential
//! or describes the network path. Each is answered `400 InvalidInputException` — "A request
//! parameter is missing or not valid." — and a refused create mints neither a source nor a
//! secret.
//!
//! RULE 3 — the authentication TYPE is fixed at creation
//! (`WebhookEventsSourceConfiguration$AuthConfiguration`: "Exactly one authentication type
//! must be set, and it can't be changed after the EventSource is created"), and deleting the
//! EventSource releases the secret it owns.
//!
//! Secrets Manager is mounted beside this service on ONE engine here, exactly as the router
//! mounts them, because the rule is about what the two agree on: the secret this service
//! reports is the one that service answers for.
//!
//! The rows span what the rules generalise over: all three authentication types, a
//! credential the request supplies and one it leaves to the service, and one case per class
//! of refusal.

use std::sync::Arc;

use aws_smithy_schema::codec::Codec;
use aws_smithy_schema_server::CborCodec;
use engine::InMemoryEngine;
use serde_json::{json, Value};
use smithy_server_runtime::{DeserializableStruct, MultiServiceRouter, Operation};

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_event_source::CreateEventSource;
use eventsv2::ops::delete_event_source::DeleteEventSource;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::describe_event_source::DescribeEventSource;
use eventsv2::ops::update_event_source::UpdateEventSource;
use eventsv2::ops::types::{
    CreateEventBusInput, CreateEventSourceInput, DeleteEventSourceInput, DescribeEventBusInput,
    DescribeEventSourceInput, EventSourceConfiguration, UpdateEventSourceInput,
    WebhookAuthConfiguration, WebhookBasicHttpAuthConfiguration, WebhookEventsSourceConfiguration,
    WebhookHmacAuthConfiguration, WebhookStaticTokenAuthConfiguration,
};

use crate::modelled_input_refusal::{
    encoded, fresh_client_token, refusal, rendered, INVALID_INPUT_EXCEPTION, POLL_DEADLINE,
    POLL_INTERVAL, REGION,
};

/// The account the emulator mints ARNs under.
pub(crate) const ACCOUNT: &str = "000000000000";

/// The `X-Amz-Target` prefix of AWS Secrets Manager's awsJson1_1 wire.
const SECRETS_TARGET_PREFIX: &str = "secretsmanager";

/// An IAM role of the calling account, of the form
/// `WebhookEventsSourceConfiguration$RoleArn`'s modelled `@pattern` admits.
pub(crate) const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/webhook-ingest";

/// The opening of the name every webhook secret is created under, which
/// `WebhookSecretArn`'s own pattern pins
/// (`:secret:events-webhook(-preprod)?[!/].+`).
pub(crate) const SECRET_NAME_PREFIX: &str = "events-webhook/";

/// This service and AWS Secrets Manager, over ONE engine, each reached on its own wire.
pub(crate) struct Webhooks {
    router: MultiServiceRouter,
}

impl Webhooks {
    pub(crate) fn new() -> Self {
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Nothing here signs: the `Authorization` header carries only the credential
        // scope, which is where a service reads the Region.
        router.set_request_authentication(false);
        router.register_service(eventsv2::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        // KMS too: whether the key a webhook configuration names exists is KMS's answer,
        // and it is also the key Secrets Manager encrypts the credential under.
        router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// One call on this service's `rpcv2Cbor` wire.
    pub(crate) async fn call<O: Operation>(&self, input: &O::Input) -> (u16, bytes::Bytes) {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("/service/AWSEventsV2/operation/{}", O::NAME))
            .header("host", format!("eventsv2.{REGION}.amazonaws.com"))
            .header("content-type", "application/cbor")
            .header("smithy-protocol", "rpc-v2-cbor")
            .header("authorization", authorization("events"))
            .body(bytes::Bytes::from(encoded::<O>(input)))
            .expect("the harness request is well formed");
        let response = self.router.dispatch(request).await;
        (response.status().as_u16(), response.into_body())
    }

    /// One call of `O`, requiring a 200 and decoding the output.
    pub(crate) async fn ok<O: Operation>(&self, case: &str, input: &O::Input) -> O::Output
    where
        O::Output: DeserializableStruct,
    {
        let (status, body) = self.call::<O>(input).await;
        assert_eq!(
            status,
            200,
            "case {case:?}: {} must answer 200, got {status} with {:?}",
            O::NAME,
            rendered(&body)
        );
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&body);
        O::Output::deserialize(&mut deserializer).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: {}'s body must decode as its modelled output, got {error:?}",
                O::NAME
            )
        })
    }

    /// One AWS Secrets Manager call on its awsJson1_1 wire.
    pub(crate) async fn secrets(&self, operation: &str, request: &Value) -> (u16, Value) {
        let built = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("secretsmanager.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "x-amz-target",
                format!("{SECRETS_TARGET_PREFIX}.{operation}"),
            )
            .header("authorization", authorization("secretsmanager"))
            .body(bytes::Bytes::from(
                serde_json::to_vec(request).expect("the request body serializes"),
            ))
            .expect("the harness request is well formed");
        let response = self.router.dispatch(built).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let parsed = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
        };
        (status, parsed)
    }

    /// The credential document the secret at `secret_arn` holds, as Secrets Manager
    /// answers it — the only place a webhook credential is readable.
    pub(crate) async fn credential(&self, case: &str, secret_arn: &str) -> Value {
        let (status, answered) = self
            .secrets("GetSecretValue", &json!({ "SecretId": secret_arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSecretValue on {secret_arn} must answer 200, got {status} with \
             {answered}"
        );
        let document = answered["SecretString"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: GetSecretValue must report a SecretString, got {answered}")
        });
        serde_json::from_str(document).unwrap_or_else(|error| {
            panic!("case {case:?}: the credential must be a JSON document, got {error} in {document}")
        })
    }

    /// One AWS KMS call on its awsJson1_1 wire.
    pub(crate) async fn kms(&self, operation: &str, request: &Value) -> (u16, Value) {
        let built = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("kms.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("TrentService.{operation}"))
            .header("authorization", authorization("kms"))
            .body(bytes::Bytes::from(
                serde_json::to_vec(request).expect("the request body serializes"),
            ))
            .expect("the harness request is well formed");
        let response = self.router.dispatch(built).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let parsed = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
        };
        (status, parsed)
    }

    /// A symmetric encryption key, created through KMS's own `CreateKey`, as the ARN a
    /// caller may name it by.
    pub(crate) async fn key(&self, case: &str) -> String {
        let (status, created) = self
            .kms("CreateKey", &json!({ "Description": case }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateKey must succeed, got {status} {created}"
        );
        created["KeyMetadata"]["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateKey reports an Arn, got {created}"))
            .to_string()
    }

    /// A bus called `name`, polled until it REPORTS `ACTIVE` — an EventSource can only be
    /// created on an active bus.
    pub(crate) async fn active_bus(&self, case: &str, name: &str) -> String {
        let arn = self
            .ok::<CreateEventBus<InMemoryEngine>>(
                case,
                &CreateEventBusInput {
                    name: name.to_string(),
                    client_token: Some(fresh_client_token()),
                    ..Default::default()
                },
            )
            .await
            .event_bus_arn
            .unwrap_or_else(|| panic!("case {case:?}: CreateEventBus must report an EventBusArn"));
        let deadline = std::time::Instant::now() + POLL_DEADLINE;
        loop {
            let reported = self
                .ok::<DescribeEventBus<InMemoryEngine>>(
                    case,
                    &DescribeEventBusInput {
                        event_bus_arn: arn.clone(),
                    },
                )
                .await
                .state;
            if reported.as_deref() == Some("ACTIVE") {
                return arn;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: the bus {arn} never reported ACTIVE, last reported {reported:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// A webhook EventSource on a fresh active bus: its ARN and the ARN of the secret
    /// holding its credential.
    pub(crate) async fn webhook_source(
        &self,
        case: &str,
        name: &str,
        configuration: WebhookEventsSourceConfiguration,
    ) -> (String, String) {
        let bus = self.active_bus(case, &format!("{name}-bus")).await;
        let created = self
            .ok::<CreateEventSource<InMemoryEngine>>(
                case,
                &create_webhook_source(name, &bus, configuration),
            )
            .await;
        let arn = created
            .event_source_arn
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the create must report an EventSourceArn"));
        let secret_arn = secret_arn_of(case, created.event_source_details.as_ref());
        (arn, secret_arn)
    }
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// A `CreateEventSourceInput` carrying a webhook configuration.
pub(crate) fn create_webhook_source(
    name: &str,
    event_bus_arn: &str,
    configuration: WebhookEventsSourceConfiguration,
) -> CreateEventSourceInput {
    CreateEventSourceInput {
        name: name.to_string(),
        event_bus_arn: event_bus_arn.to_string(),
        configuration: EventSourceConfiguration::WebhookEventsConfiguration(configuration),
        description: None,
        tags: None,
        client_token: Some(fresh_client_token()),
    }
}

/// A webhook configuration authenticating `auth`, with nothing else set.
pub(crate) fn webhook(auth: WebhookAuthConfiguration) -> WebhookEventsSourceConfiguration {
    WebhookEventsSourceConfiguration {
        auth_configuration: auth,
        kms_key_identifier: None,
        role_arn: ROLE_ARN.to_string(),
        metadata_http_headers: None,
        deduplication_configuration: None,
        log_configuration: None,
    }
}

/// A static-token configuration whose token is `secret_value`, or one the service
/// generates a token for.
pub(crate) fn static_token(secret_value: Option<&str>) -> WebhookAuthConfiguration {
    WebhookAuthConfiguration::StaticTokenAuthConfiguration(WebhookStaticTokenAuthConfiguration {
        token_http_header: "X-Webhook-Secret".to_string(),
        secret_value: secret_value.map(str::to_string),
    })
}

/// An HTTP Basic configuration stating both members, or neither.
pub(crate) fn basic_http(pair: Option<(&str, &str)>) -> WebhookAuthConfiguration {
    WebhookAuthConfiguration::BasicHttpAuthConfiguration(WebhookBasicHttpAuthConfiguration {
        username: pair.map(|(username, _)| username.to_string()),
        password: pair.map(|(_, password)| password.to_string()),
    })
}

/// An HMAC configuration signing the body alone, whose key is `secret_value` or one the
/// service generates.
///
/// `BODY` is the one `SignedMessageComposition` that requires no timestamp header
/// (`smithy_query(query="doc", shape="WebhookHmacAuthConfiguration",
/// member="SignedMessageComposition")`).
pub(crate) fn hmac(secret_value: Option<&str>) -> WebhookAuthConfiguration {
    WebhookAuthConfiguration::HmacAuthConfiguration(WebhookHmacAuthConfiguration {
        algorithm: "SHA256".to_string(),
        encoding: "HEX".to_string(),
        signature_http_header: "X-Hub-Signature-256".to_string(),
        signed_message_composition: "BODY".to_string(),
        secret_value: secret_value.map(str::to_string),
        ..Default::default()
    })
}

/// The `SecretArn` an `EventSourceDetails` reports, required of every webhook source.
pub(crate) fn secret_arn_of(
    case: &str,
    details: Option<&eventsv2::ops::types::EventSourceDetails>,
) -> String {
    let details =
        details.unwrap_or_else(|| panic!("case {case:?}: a webhook source reports its details"));
    let webhook = details.webhook_details.as_ref().unwrap_or_else(|| {
        panic!("case {case:?}: a webhook source's details carry WebhookDetails, got {details:?}")
    });
    webhook
        .secret_arn
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: WebhookDetails carries a SecretArn, got {webhook:?}"))
}

/// The secret members a read of an EventSource must never report, for each
/// authentication type: the model says so of every one of them.
fn reported_secret_members(configuration: &EventSourceConfiguration) -> Vec<(&'static str, bool)> {
    let EventSourceConfiguration::WebhookEventsConfiguration(webhook) = configuration else {
        panic!("a webhook source reports a webhook configuration, got {configuration:?}");
    };
    match &webhook.auth_configuration {
        WebhookAuthConfiguration::StaticTokenAuthConfiguration(auth) => {
            vec![("StaticTokenAuthConfiguration.SecretValue", auth.secret_value.is_some())]
        }
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(auth) => vec![
            ("BasicHttpAuthConfiguration.Username", auth.username.is_some()),
            ("BasicHttpAuthConfiguration.Password", auth.password.is_some()),
        ],
        WebhookAuthConfiguration::HmacAuthConfiguration(auth) => {
            vec![("HmacAuthConfiguration.SecretValue", auth.secret_value.is_some())]
        }
    }
}

/// The `WebhookAuthConfiguration` member a configuration states, as the model spells it.
pub(crate) fn auth_member(configuration: &EventSourceConfiguration) -> &'static str {
    let EventSourceConfiguration::WebhookEventsConfiguration(webhook) = configuration else {
        panic!("a webhook source reports a webhook configuration, got {configuration:?}");
    };
    match &webhook.auth_configuration {
        WebhookAuthConfiguration::StaticTokenAuthConfiguration(_) => {
            "StaticTokenAuthConfiguration"
        }
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(_) => "BasicHttpAuthConfiguration",
        WebhookAuthConfiguration::HmacAuthConfiguration(_) => "HmacAuthConfiguration",
    }
}

#[tokio::test]
async fn a_webhook_source_reports_a_secret_secrets_manager_really_holds() {
    let wire = Webhooks::new();

    // (case, configuration, the `WebhookAuthConfiguration` member it states, the credential
    // member the secret holds, the value the request supplied where it supplied one)
    let rows: [(&str, WebhookAuthConfiguration, &str, &str, Option<&str>); 5] = [
        (
            "a static token the request supplies",
            static_token(Some("supplied-static-token")),
            "StaticTokenAuthConfiguration",
            "StaticTokenSecretValue",
            Some("supplied-static-token"),
        ),
        (
            "a static token the service generates",
            static_token(None),
            "StaticTokenAuthConfiguration",
            "StaticTokenSecretValue",
            None,
        ),
        (
            "an HTTP Basic pair the request supplies",
            basic_http(Some(("provider", "supplied-password"))),
            "BasicHttpAuthConfiguration",
            "BasicHttpPassword",
            Some("supplied-password"),
        ),
        (
            "an HTTP Basic pair the service generates",
            basic_http(None),
            "BasicHttpAuthConfiguration",
            "BasicHttpPassword",
            None,
        ),
        (
            "an HMAC key the request supplies",
            hmac(Some("supplied-hmac-signing-key")),
            "HmacAuthConfiguration",
            "HmacSecretValue",
            Some("supplied-hmac-signing-key"),
        ),
    ];

    for (index, (case, auth, auth_type, member, supplied)) in rows.into_iter().enumerate() {
        let name = format!("webhook-source-{index}");
        let (arn, secret_arn) = wire.webhook_source(case, &name, webhook(auth)).await;

        // The ARN's type segment is the service's own, set from the configuration variant.
        assert!(
            arn.contains(":event-sourcev2/webhook/"),
            "case {case:?}: a webhook source's ARN carries the webhook type segment, got {arn:?}"
        );
        let expected_prefix =
            format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:{SECRET_NAME_PREFIX}");
        assert!(
            secret_arn.starts_with(&expected_prefix),
            "case {case:?}: expected a SecretArn under {expected_prefix:?}, got {secret_arn:?}"
        );

        // The credential is readable from SECRETS MANAGER, under the member the model
        // names it by — and it is the value the request supplied where it supplied one.
        let document = wire.credential(case, &secret_arn).await;
        let held = document[member].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: the secret holds {member}, got {document}")
        });
        if let Some(supplied) = supplied {
            assert_eq!(
                held, supplied,
                "case {case:?}: the secret must hold the supplied value, got {held:?}"
            );
        } else {
            assert!(
                held.len() >= 6,
                "case {case:?}: a generated credential sits inside WebhookSecretValue's \
                 modelled length 6..512, got {} characters",
                held.len()
            );
        }

        // A read of the EventSource reports the same secret and NO credential.
        let described = wire
            .ok::<DescribeEventSource<InMemoryEngine>>(
                case,
                &DescribeEventSourceInput {
                    event_source_arn: arn.clone(),
                },
            )
            .await;
        assert_eq!(
            secret_arn_of(case, described.event_source_details.as_ref()),
            secret_arn,
            "case {case:?}: every read reports the same SecretArn"
        );
        let configuration = described
            .configuration
            .as_ref()
            .unwrap_or_else(|| panic!("case {case:?}: the read reports the configuration"));
        assert_eq!(
            auth_member(configuration),
            auth_type,
            "case {case:?}: the read reports the authentication type that was created"
        );
        for (member, reported) in reported_secret_members(configuration) {
            assert!(
                !reported,
                "case {case:?}: a read must report no credential, but {member} was reported"
            );
        }
    }
}

#[tokio::test]
async fn a_webhook_configuration_the_model_refuses_mints_nothing() {
    let wire = Webhooks::new();
    let bus = wire.active_bus("refusals", "webhook-refusal-bus").await;

    // (case, configuration, the whole `Message` the refusal carries)
    let rows: Vec<(&str, WebhookEventsSourceConfiguration, String)> = vec![
        (
            "HTTP Basic stating only the username",
            webhook(WebhookAuthConfiguration::BasicHttpAuthConfiguration(
                WebhookBasicHttpAuthConfiguration {
                    username: Some("provider".to_string()),
                    password: None,
                },
            )),
            "BasicHttpAuthConfiguration must state both Username and Password or neither; \
             Password is missing"
                .to_string(),
        ),
        (
            "HTTP Basic stating only the password",
            webhook(WebhookAuthConfiguration::BasicHttpAuthConfiguration(
                WebhookBasicHttpAuthConfiguration {
                    username: None,
                    password: Some("only-a-password".to_string()),
                },
            )),
            "BasicHttpAuthConfiguration must state both Username and Password or neither; \
             Username is missing"
                .to_string(),
        ),
        (
            "a token header an HTTP intermediary may rewrite",
            webhook(WebhookAuthConfiguration::StaticTokenAuthConfiguration(
                WebhookStaticTokenAuthConfiguration {
                    token_http_header: "Content-Length".to_string(),
                    secret_value: None,
                },
            )),
            "StaticTokenAuthConfiguration.TokenHttpHeader must not name the reserved header \
             Content-Length"
                .to_string(),
        ),
        (
            "a token header of the edge's forwarded family",
            webhook(WebhookAuthConfiguration::StaticTokenAuthConfiguration(
                WebhookStaticTokenAuthConfiguration {
                    token_http_header: "X-Forwarded-For".to_string(),
                    secret_value: None,
                },
            )),
            "StaticTokenAuthConfiguration.TokenHttpHeader must not name the reserved header \
             X-Forwarded-For"
                .to_string(),
        ),
        (
            "an HMAC signature over the timestamp with no timestamp header",
            webhook(WebhookAuthConfiguration::HmacAuthConfiguration(
                WebhookHmacAuthConfiguration {
                    algorithm: "SHA256".to_string(),
                    encoding: "HEX".to_string(),
                    signature_http_header: "X-Signature".to_string(),
                    signed_message_composition: "TIMESTAMP_DOT_BODY".to_string(),
                    ..Default::default()
                },
            )),
            "HmacAuthConfiguration must state TimestampHttpHeader for \
             SignedMessageComposition TIMESTAMP_DOT_BODY"
                .to_string(),
        ),
        (
            "an HMAC signature over the message id with no message-id header",
            webhook(WebhookAuthConfiguration::HmacAuthConfiguration(
                WebhookHmacAuthConfiguration {
                    algorithm: "SHA1".to_string(),
                    encoding: "BASE64".to_string(),
                    signature_http_header: "X-Signature".to_string(),
                    timestamp_http_header: Some("X-Timestamp".to_string()),
                    signed_message_composition: "MESSAGE_ID_DOT_TIMESTAMP_DOT_BODY".to_string(),
                    ..Default::default()
                },
            )),
            "HmacAuthConfiguration must state MessageIdHttpHeader for \
             SignedMessageComposition MESSAGE_ID_DOT_TIMESTAMP_DOT_BODY"
                .to_string(),
        ),
        (
            "one header carrying both the signature and the timestamp",
            webhook(WebhookAuthConfiguration::HmacAuthConfiguration(
                WebhookHmacAuthConfiguration {
                    algorithm: "SHA256".to_string(),
                    encoding: "HEX".to_string(),
                    signature_http_header: "X-Signature".to_string(),
                    timestamp_http_header: Some("X-Signature".to_string()),
                    signed_message_composition: "TIMESTAMP_DOT_BODY".to_string(),
                    ..Default::default()
                },
            )),
            "HmacAuthConfiguration must state Delimiter when TimestampHttpHeader names the \
             same header as SignatureHttpHeader"
                .to_string(),
        ),
        (
            "a role of another account",
            WebhookEventsSourceConfiguration {
                role_arn: "arn:aws:iam::111111111111:role/webhook-ingest".to_string(),
                ..webhook(static_token(None))
            },
            "RoleArn must be an IAM role of the calling account, got \
             arn:aws:iam::111111111111:role/webhook-ingest"
                .to_string(),
        ),
        (
            "a metadata header listed twice, in two cases",
            WebhookEventsSourceConfiguration {
                metadata_http_headers: Some(vec![
                    "X-Event-Type".to_string(),
                    "x-event-type".to_string(),
                ]),
                ..webhook(static_token(None))
            },
            "MetadataHttpHeaders must not repeat a header name, got x-event-type twice"
                .to_string(),
        ),
        (
            "a metadata header that carries credentials",
            WebhookEventsSourceConfiguration {
                metadata_http_headers: Some(vec!["Authorization".to_string()]),
                ..webhook(static_token(None))
            },
            "MetadataHttpHeaders must not list the header Authorization".to_string(),
        ),
        (
            "a metadata header that is the one carrying the static token",
            WebhookEventsSourceConfiguration {
                metadata_http_headers: Some(vec!["x-webhook-secret".to_string()]),
                ..webhook(static_token(None))
            },
            "MetadataHttpHeaders must not list x-webhook-secret, the header carrying this \
             EventSource's static token"
                .to_string(),
        ),
    ];

    for (index, (case, configuration, message)) in rows.into_iter().enumerate() {
        let name = format!("refused-webhook-{index}");
        let (status, body) = wire
            .call::<CreateEventSource<InMemoryEngine>>(&create_webhook_source(
                &name,
                &bus,
                configuration,
            ))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: CreateEventSource must answer 400, got {status} with {:?}",
            rendered(&body)
        );
        let (code, answered) = refusal(case, &body);
        assert_eq!(
            code, INVALID_INPUT_EXCEPTION,
            "case {case:?}: expected {INVALID_INPUT_EXCEPTION}, got {code:?} with {answered:?}"
        );
        assert_eq!(
            answered, message,
            "case {case:?}: expected {message:?}, got {answered:?}"
        );
    }

    // How MANY headers may be listed is the member's own modelled `@length` of at most 20
    // ("The HTTP request headers to add to each event's metadata, up to 20"), refused at
    // the request boundary in this service's own error shape: the envelope names the
    // member and the bound.
    let case = "one metadata header past the documented twenty";
    let (status, body) = wire
        .call::<CreateEventSource<InMemoryEngine>>(&create_webhook_source(
            "too-many-metadata-headers",
            &bus,
            WebhookEventsSourceConfiguration {
                metadata_http_headers: Some(
                    (0..21).map(|index| format!("X-Event-{index}")).collect(),
                ),
                ..webhook(static_token(None))
            },
        ))
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: CreateEventSource must answer 400, got {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        code, INVALID_INPUT_EXCEPTION,
        "case {case:?}: expected {INVALID_INPUT_EXCEPTION}, got {code:?} with {message:?}"
    );
    assert!(
        message.contains("metadataHttpHeaders") && message.contains("20"),
        "case {case:?}: the refusal must name the member and its bound, got {message:?}"
    );

    // A refused create minted no source, so every name above is still free and no secret
    // was left standing: the one secret Secrets Manager holds is none.
    let (status, listed) = wire.secrets("ListSecrets", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListSecrets must answer 200, got {status} with {listed}"
    );
    let held = listed["SecretList"].as_array().map_or(0, Vec::len);
    assert_eq!(
        held, 0,
        "a refused create must mint no secret, but Secrets Manager holds {held}: {listed}"
    );
}

#[tokio::test]
async fn a_webhook_sources_authentication_type_is_fixed_at_creation() {
    let wire = Webhooks::new();

    // (case, the configuration an update carries, the message it is refused with)
    let rows: [(&str, WebhookAuthConfiguration, &str); 2] = [
        (
            "HTTP Basic in place of the static token",
            basic_http(Some(("provider", "another-password"))),
            "AuthConfiguration is immutable: the authentication type must remain \
             StaticTokenAuthConfiguration",
        ),
        (
            "HMAC in place of the static token",
            hmac(None),
            "AuthConfiguration is immutable: the authentication type must remain \
             StaticTokenAuthConfiguration",
        ),
    ];

    for (index, (case, auth, message)) in rows.into_iter().enumerate() {
        let name = format!("immutable-auth-{index}");
        let (arn, secret_arn) = wire
            .webhook_source(case, &name, webhook(static_token(None)))
            .await;
        let (status, body) = wire
            .call::<UpdateEventSource<InMemoryEngine>>(&UpdateEventSourceInput {
                event_source_arn: arn.clone(),
                configuration: Some(EventSourceConfiguration::WebhookEventsConfiguration(
                    webhook(auth),
                )),
                description: None,
            })
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: UpdateEventSource must answer 400, got {status} with {:?}",
            rendered(&body)
        );
        let (code, answered) = refusal(case, &body);
        assert_eq!(
            (code.as_str(), answered.as_str()),
            (INVALID_INPUT_EXCEPTION, message),
            "case {case:?}: expected {INVALID_INPUT_EXCEPTION} {message:?}"
        );

        // An update that keeps the type is applied, and it leaves the credential where it
        // is: the secret is the same one, with the same value in it.
        let before = wire.credential(case, &secret_arn).await;
        let updated = wire
            .ok::<UpdateEventSource<InMemoryEngine>>(
                case,
                &UpdateEventSourceInput {
                    event_source_arn: arn.clone(),
                    configuration: Some(EventSourceConfiguration::WebhookEventsConfiguration(
                        webhook(static_token(None)),
                    )),
                    description: Some("the provider's events".to_string()),
                },
            )
            .await;
        assert_eq!(
            updated.event_source_arn.as_deref(),
            Some(arn.as_str()),
            "case {case:?}: an applied update answers for the same source"
        );
        let described = wire
            .ok::<DescribeEventSource<InMemoryEngine>>(
                case,
                &DescribeEventSourceInput {
                    event_source_arn: arn.clone(),
                },
            )
            .await;
        assert_eq!(
            secret_arn_of(case, described.event_source_details.as_ref()),
            secret_arn,
            "case {case:?}: an update leaves the SecretArn unchanged"
        );
        assert_eq!(
            wire.credential(case, &secret_arn).await,
            before,
            "case {case:?}: an update rotates no credential"
        );
    }
}

#[tokio::test]
async fn the_kms_key_of_a_webhook_sources_secret_is_the_one_kms_holds() {
    let wire = Webhooks::new();
    let bus = wire.active_bus("kms", "webhook-kms-bus").await;

    // A key KMS really holds encrypts the credential: the secret Secrets Manager created
    // reports that very key.
    let case = "a key KMS holds";
    let key = wire.key(case).await;
    let created = wire
        .ok::<CreateEventSource<InMemoryEngine>>(
            case,
            &create_webhook_source(
                "webhook-with-a-key",
                &bus,
                WebhookEventsSourceConfiguration {
                    kms_key_identifier: Some(key.clone()),
                    ..webhook(static_token(None))
                },
            ),
        )
        .await;
    let secret_arn = secret_arn_of(case, created.event_source_details.as_ref());
    let (status, described) = wire
        .secrets("DescribeSecret", &json!({ "SecretId": secret_arn }))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSecret must answer 200, got {status} with {described}"
    );
    assert_eq!(
        described["KmsKeyId"].as_str(),
        Some(key.as_str()),
        "case {case:?}: the credential must be encrypted under the key the configuration \
         named, got {described}"
    );

    // Keys KMS does NOT hold, each well formed so the refusal is about the key not
    // existing rather than about the identifier's form.
    let rows: [(&str, String); 3] = [
        (
            "a key ARN KMS never issued",
            format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/00000000-0000-0000-0000-000000000000"),
        ),
        (
            "a second key ARN KMS never issued",
            format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/11111111-2222-3333-4444-555555555555"),
        ),
        (
            "a bare key id KMS never issued",
            "9f8e7d6c-5b4a-3928-1706-fedcba987654".to_string(),
        ),
    ];
    for (index, (case, identifier)) in rows.into_iter().enumerate() {
        let (status, body) = wire
            .call::<CreateEventSource<InMemoryEngine>>(&create_webhook_source(
                &format!("webhook-absent-key-{index}"),
                &bus,
                WebhookEventsSourceConfiguration {
                    kms_key_identifier: Some(identifier),
                    ..webhook(static_token(None))
                },
            ))
            .await;
        assert_eq!(
            status, 403,
            "case {case:?}: CreateEventSource must answer 403, got {status} with {:?}",
            rendered(&body)
        );
        let (code, message) = refusal(case, &body);
        assert_eq!(
            (code.as_str(), message.as_str()),
            (
                "AccessDeniedException",
                eventsv2::state::KMS_KEY_NOT_FOUND_EVENT_SOURCE_MESSAGE
            ),
            "case {case:?}: expected the KMS refusal of this class, got {code:?} {message:?}"
        );
    }

    // Only the one secret of the source that WAS created is held: a refused create minted
    // neither a source nor a credential.
    let (status, listed) = wire.secrets("ListSecrets", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListSecrets must answer 200, got {status} with {listed}"
    );
    assert_eq!(
        listed["SecretList"].as_array().map_or(0, Vec::len),
        1,
        "only the served create may have minted a secret, got {listed}"
    );
}

#[tokio::test]
async fn deleting_a_webhook_source_releases_the_secret_it_owns() {
    let wire = Webhooks::new();

    for (index, (case, auth)) in [
        ("a static-token source", static_token(None)),
        ("an HMAC source", hmac(None)),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("released-webhook-{index}");
        let (arn, secret_arn) = wire.webhook_source(case, &name, webhook(auth)).await;
        // The secret is readable while the source stands.
        let _ = wire.credential(case, &secret_arn).await;

        wire.ok::<DeleteEventSource<InMemoryEngine>>(
            case,
            &DeleteEventSourceInput {
                event_source_arn: arn.clone(),
            },
        )
        .await;

        // Secrets Manager owns the secret's lifecycle, so what says the credential was
        // released is THAT service: the secret it reports is scheduled for deletion, and
        // its value no longer reads.
        let (status, described) = wire
            .secrets("DescribeSecret", &json!({ "SecretId": secret_arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeSecret must answer 200, got {status} with {described}"
        );
        assert!(
            !described["DeletedDate"].is_null(),
            "case {case:?}: the secret of a deleted source must be scheduled for deletion, \
             got {described}"
        );
        let (status, answered) = wire
            .secrets("GetSecretValue", &json!({ "SecretId": secret_arn }))
            .await;
        assert_ne!(
            status, 200,
            "case {case:?}: the credential of a deleted source must no longer read, got \
             {status} with {answered}"
        );
    }
}
