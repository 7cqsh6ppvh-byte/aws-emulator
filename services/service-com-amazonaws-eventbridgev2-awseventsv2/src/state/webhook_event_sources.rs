// SPDX-License-Identifier: CC0-1.0

//! The WEBHOOK EventSource: the third origin an `EventSourceConfiguration`
//! names, what a request carrying one has to state before a source can be minted
//! from it, and the credential such a source keeps in AWS Secrets Manager.
//!
//! `EventSourceType` words the three origins — "AWS_SERVICE_EVENTS - Events from
//! an AWS service", "PARTNER_EVENTS - Events from a partner event source",
//! "WEBHOOK_EVENTS - Events that a third-party provider sends to a webhook URL" —
//! and a webhook source is the one of them whose configuration carries a SECRET:
//! `WebhookStaticTokenAuthConfiguration$SecretValue` documents that "EventBridge
//! stores the token only in AWS Secrets Manager and never returns it, including
//! from DescribeEventSource", and `WebhookBasicHttpAuthConfiguration` says the
//! same of the username and the password. Two rules follow, and both are applied
//! here:
//!
//! 1. the credential lives in Secrets Manager and NOWHERE else, so what this
//!    store keeps of an authentication configuration is that configuration with
//!    every secret member cleared ([`stored_webhook_configuration`]) — a read can
//!    then project the stored configuration as it stands and still return no
//!    secret, because the store holds none;
//! 2. the secret is a resource of Secrets Manager, so it is CREATED there
//!    ([`super::webhook_secret`]) and the `SecretArn` a response reports is the
//!    one that service allocated.
//!
//! Nothing here writes to the store and nothing here is a refusal's envelope:
//! each reading hands back the whole `Message` of the refusal (or the fact of
//! it), and the handler that asked chooses the modelled exception it travels in.

use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

use crate::ops::types::{
    LogConfiguration, WebhookAuthConfiguration, WebhookBasicHttpAuthConfiguration,
    WebhookCredential, WebhookEventsSourceConfiguration, WebhookHmacAuthConfiguration,
    WebhookStaticTokenAuthConfiguration,
};

/// The ARN type segment of an EventSource that receives a provider's webhook
/// requests, which `EventSourceArn`'s pattern admits beside `aws.service` and
/// `aws.partner`:
/// `event-sourcev2\/(aws\.service|aws\.partner|webhook)\/<name>\/<id>`.
pub const ORIGIN_TYPE_WEBHOOK: &str = "webhook";

/// The `EventSourceType` of a source whose origin is a third-party provider's
/// webhook requests, as that enum's third value names it.
pub const EVENT_SOURCE_TYPE_WEBHOOK_EVENTS: &str = "WEBHOOK_EVENTS";

/// The `WebhookAuthConfiguration` member a provider sending a static token in a
/// header authenticates under, as the model spells it — the name a refusal names
/// the request's own member by.
pub const STATIC_TOKEN_AUTH_MEMBER: &str = "StaticTokenAuthConfiguration";

/// The member a provider using HTTP Basic authentication authenticates under.
pub const BASIC_HTTP_AUTH_MEMBER: &str = "BasicHttpAuthConfiguration";

/// The member a provider signing each request with an HMAC authenticates under.
pub const HMAC_AUTH_MEMBER: &str = "HmacAuthConfiguration";

/// The `WebhookCredential` member a static-token source's rotation carries.
pub const STATIC_TOKEN_CREDENTIAL_MEMBER: &str = "StaticTokenSecretValue";

/// The member an HTTP Basic source's rotation carries: "For HTTP Basic
/// authentication, only the password changes. The username does not change"
/// (`RotateWebhookCredentials`).
pub const BASIC_HTTP_CREDENTIAL_MEMBER: &str = "BasicHttpPassword";

/// The member an HMAC source's rotation carries.
pub const HMAC_CREDENTIAL_MEMBER: &str = "HmacSecretValue";

/// The `SignedMessageComposition` that signs the request body alone, which
/// requires no header beyond the signature's own.
pub const SIGNED_MESSAGE_BODY: &str = "BODY";

/// The composition `<timestamp>.<body>`, which "Requires TimestampHttpHeader".
pub const SIGNED_MESSAGE_TIMESTAMP_DOT_BODY: &str = "TIMESTAMP_DOT_BODY";

/// The composition `<messageId>.<timestamp>.<body>`, which "Requires
/// TimestampHttpHeader and MessageIdHttpHeader".
pub const SIGNED_MESSAGE_ID_DOT_TIMESTAMP_DOT_BODY: &str =
    "MESSAGE_ID_DOT_TIMESTAMP_DOT_BODY";

/// The header names a webhook configuration may name neither as the header
/// carrying its credential nor among its `MetadataHttpHeaders`.
///
/// `WebhookStaticTokenAuthConfiguration$TokenHttpHeader` states the class:
/// "Reserved names are rejected: the names EventBridge's edge writes, such as
/// Host and the X-Forwarded-* family, and the hop-by-hop and framing names an
/// HTTP intermediary may rewrite, such as Connection and Content-Length.
/// Authorization is allowed." The two examples it gives are the edge's own
/// addressing names; the rest of the list is the hop-by-hop set HTTP itself
/// publishes (RFC 9110's `Connection` option names, plus the framing header
/// `Content-Length` and the `Transfer-Encoding` that replaces it), so nothing
/// here is invented: a proxy is permitted to rewrite exactly these.
///
/// Compared case-insensitively, because "Header names are case-insensitive"
/// (`WebhookEventsSourceConfiguration$MetadataHttpHeaders`).
pub const RESERVED_HTTP_HEADERS: [&str; 10] = [
    "host",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
];

/// The prefix of the header family EventBridge's own edge writes, which a
/// configuration may not name either: `TokenHttpHeader` names "the X-Forwarded-*
/// family" beside `Host`.
pub const FORWARDED_HEADER_PREFIX: &str = "x-forwarded-";

/// The header names that may not be added to an event's metadata on top of
/// [`RESERVED_HTTP_HEADERS`]: `MetadataHttpHeaders` excludes "Headers that carry
/// credentials or that describe the network path, and the header that carries the
/// static token".
///
/// `Authorization` is one of them HERE even though `TokenHttpHeader` allows it:
/// it is the header HTTP Basic authentication itself travels in, so copying it
/// onto an event would copy the credential onto the bus. The header carrying the
/// static token is excluded by the configuration it is named in rather than by
/// this list ([`metadata_headers_fault`]).
pub const CREDENTIAL_AND_PATH_HEADERS: [&str; 4] = ["authorization", "cookie", "forwarded", "via"];

/// How long a `ClientToken` replays one EventSource's rotation for.
///
/// `RotateWebhookCredentials` documents the window: "A retry with the same
/// ClientToken within 8 hours returns the same result and does not rotate
/// again."
pub const ROTATION_REPLAY_WINDOW: Duration = Duration::from_secs(8 * 60 * 60);

/// The window the rotation rate is counted over: "If you rotate the credential
/// of one EventSource too many times in 24 hours, EventBridge returns
/// LimitExceededException. Retry later. The limit becomes available again
/// automatically" (`RotateWebhookCredentials`).
pub const ROTATION_RATE_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

/// How many rotations of ONE EventSource this emulator serves inside
/// [`ROTATION_RATE_WINDOW`].
///
/// AWS publishes no number for "too many times in 24 hours", so this ceiling is
/// the EMULATOR's own — well above what rotating a credential on a schedule
/// takes, and low enough that the modelled `LimitExceededException` the operation
/// documents for that case is reachable. Past it the rotation is refused and the
/// credential is unchanged; the window slides, so the limit "becomes available
/// again automatically" as the oldest rotation leaves it.
pub const MAX_ROTATIONS_PER_WINDOW: usize = 10;

/// One rotation of a webhook EventSource's credential, kept so a retry carrying
/// the same `ClientToken` is answered as a replay rather than rotating again, and
/// so the rate above can be counted.
///
/// The credential is NOT here — it is in Secrets Manager — only a digest of it,
/// which is what separates a retry of the same request from a different request
/// reusing its token.
#[derive(Debug, Clone)]
pub struct WebhookRotation {
    /// The `ClientToken` the rotation carried, or `None` for one that carried
    /// none: such a rotation is matched against nothing, exactly as a create
    /// that states no token is, but it still counts toward the rate.
    pub client_token: Option<String>,
    /// A digest of the credential the request SUPPLIED, so the same token
    /// arriving with another credential is the mismatch the operation models;
    /// `None` for a rotation that supplied none and had one generated, which is
    /// what a retry of it also asks for.
    pub credential_digest: Option<String>,
    /// When it happened, which is what both windows above are measured from.
    pub at: SystemTime,
}

/// What a rotation request's `ClientToken` matches among the rotations an
/// EventSource remembers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationReplay {
    /// No remembered rotation carried this token inside the replay window, so
    /// the request rotates the credential.
    Fresh,
    /// The same token and the same credential: "A retry with the same
    /// ClientToken within 8 hours returns the same result and does not rotate
    /// again."
    Replay,
    /// The same token with a different credential, which is the
    /// `IdempotentParameterMismatchException` the operation models.
    Mismatch,
}

/// The `EventSourceType` member value and the ARN type segment a webhook
/// configuration's auth variant is named by, as the model spells the union's
/// members.
#[must_use]
pub fn auth_configuration_member(auth: &WebhookAuthConfiguration) -> &'static str {
    match auth {
        WebhookAuthConfiguration::StaticTokenAuthConfiguration(_) => STATIC_TOKEN_AUTH_MEMBER,
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(_) => BASIC_HTTP_AUTH_MEMBER,
        WebhookAuthConfiguration::HmacAuthConfiguration(_) => HMAC_AUTH_MEMBER,
    }
}

/// The `WebhookCredential` member a rotation of a source authenticating this way
/// has to carry, as the model spells that union's members.
#[must_use]
pub fn credential_member(auth: &WebhookAuthConfiguration) -> &'static str {
    match auth {
        WebhookAuthConfiguration::StaticTokenAuthConfiguration(_) => {
            STATIC_TOKEN_CREDENTIAL_MEMBER
        }
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(_) => BASIC_HTTP_CREDENTIAL_MEMBER,
        WebhookAuthConfiguration::HmacAuthConfiguration(_) => HMAC_CREDENTIAL_MEMBER,
    }
}

/// The member a `WebhookCredential` states, as the model spells it.
#[must_use]
pub fn credential_variant_member(credential: &WebhookCredential) -> &'static str {
    match credential {
        WebhookCredential::StaticTokenSecretValue(_) => STATIC_TOKEN_CREDENTIAL_MEMBER,
        WebhookCredential::BasicHttpPassword(_) => BASIC_HTTP_CREDENTIAL_MEMBER,
        WebhookCredential::HmacSecretValue(_) => HMAC_CREDENTIAL_MEMBER,
    }
}

/// The value a `WebhookCredential` carries, whichever member states it.
#[must_use]
pub fn credential_value(credential: &WebhookCredential) -> &str {
    match credential {
        WebhookCredential::StaticTokenSecretValue(value)
        | WebhookCredential::BasicHttpPassword(value)
        | WebhookCredential::HmacSecretValue(value) => value,
    }
}

/// Why `configuration` is not a webhook configuration this service can receive
/// events under, or `None` when it is one.
///
/// Every rule is the MODEL's own, read off the members' documentation: the role
/// belongs to the calling account, the header a credential travels in is not one
/// an intermediary may rewrite, an HTTP Basic credential is stated whole or not
/// at all, an HMAC configuration states the headers its
/// `SignedMessageComposition` needs, and the metadata headers are a set of
/// at most twenty names none of which carries a credential or describes the
/// network path.
///
/// The `Some` is the whole `Message` of the refusal, so it names the member the
/// request got wrong.
#[must_use]
pub fn webhook_configuration_fault(
    configuration: &WebhookEventsSourceConfiguration,
) -> Option<String> {
    // "IAM role the service assumes to put the webhook's events on the event
    // bus. Must belong to the calling account"
    // (`WebhookEventsSourceConfiguration$RoleArn`) — the same reading the
    // subscriber's own `RoleArn` is held to.
    if super::role_is_not_the_callers(&configuration.role_arn) {
        return Some(format!(
            "RoleArn must be an IAM role of the calling account, got {}",
            configuration.role_arn
        ));
    }
    auth_configuration_fault(&configuration.auth_configuration)
        .or_else(|| metadata_headers_fault(configuration))
}

/// Why this authentication configuration is not one a provider could
/// authenticate with, or `None` when it is one.
fn auth_configuration_fault(auth: &WebhookAuthConfiguration) -> Option<String> {
    match auth {
        WebhookAuthConfiguration::StaticTokenAuthConfiguration(configuration) => {
            reserved_header_fault(
                &format!("{STATIC_TOKEN_AUTH_MEMBER}.TokenHttpHeader"),
                &configuration.token_http_header,
            )
        }
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(configuration) => {
            basic_http_fault(configuration)
        }
        WebhookAuthConfiguration::HmacAuthConfiguration(configuration) => hmac_fault(configuration),
    }
}

/// Why this HTTP Basic configuration is not one, or `None` when it is one.
///
/// One rule, the shape's own: "Supply both Username and Password, or omit both so
/// that EventBridge generates the pair. Supplying only one fails with
/// InvalidInputException."
fn basic_http_fault(configuration: &WebhookBasicHttpAuthConfiguration) -> Option<String> {
    match (
        configuration.username.is_some(),
        configuration.password.is_some(),
    ) {
        (true, true) | (false, false) => None,
        (true, false) => Some(format!(
            "{BASIC_HTTP_AUTH_MEMBER} must state both Username and Password or neither; Password \
             is missing"
        )),
        (false, true) => Some(format!(
            "{BASIC_HTTP_AUTH_MEMBER} must state both Username and Password or neither; Username \
             is missing"
        )),
    }
}

/// Why this HMAC configuration is not one, or `None` when it is one.
///
/// The members it must state follow from the ones it does state, as the model
/// documents: `SignedMessageComposition` "TIMESTAMP_DOT_BODY … Requires
/// TimestampHttpHeader" and "MESSAGE_ID_DOT_TIMESTAMP_DOT_BODY … Requires
/// TimestampHttpHeader and MessageIdHttpHeader";
/// `TimestampHttpHeader` is also "Required … when TimestampToleranceInSeconds is
/// set"; and `SignatureHttpHeader` states that "When TimestampHttpHeader names
/// the same header, Delimiter, SignaturePrefix and TimestampPrefix are all
/// required".
fn hmac_fault(configuration: &WebhookHmacAuthConfiguration) -> Option<String> {
    if let Some(fault) = reserved_header_fault(
        &format!("{HMAC_AUTH_MEMBER}.SignatureHttpHeader"),
        &configuration.signature_http_header,
    ) {
        return Some(fault);
    }
    if let Some(header) = configuration.timestamp_http_header.as_deref() {
        if let Some(fault) =
            reserved_header_fault(&format!("{HMAC_AUTH_MEMBER}.TimestampHttpHeader"), header)
        {
            return Some(fault);
        }
    }
    if let Some(header) = configuration.message_id_http_header.as_deref() {
        if let Some(fault) =
            reserved_header_fault(&format!("{HMAC_AUTH_MEMBER}.MessageIdHttpHeader"), header)
        {
            return Some(fault);
        }
    }
    let composition = configuration.signed_message_composition.as_str();
    let timestamp_required = composition == SIGNED_MESSAGE_TIMESTAMP_DOT_BODY
        || composition == SIGNED_MESSAGE_ID_DOT_TIMESTAMP_DOT_BODY
        || configuration.timestamp_tolerance_in_seconds.is_some();
    if timestamp_required && configuration.timestamp_http_header.is_none() {
        return Some(format!(
            "{HMAC_AUTH_MEMBER} must state TimestampHttpHeader for \
             SignedMessageComposition {composition}"
        ));
    }
    if composition == SIGNED_MESSAGE_ID_DOT_TIMESTAMP_DOT_BODY
        && configuration.message_id_http_header.is_none()
    {
        return Some(format!(
            "{HMAC_AUTH_MEMBER} must state MessageIdHttpHeader for \
             SignedMessageComposition {composition}"
        ));
    }
    // One header carrying both the signature and the timestamp has to say where
    // each part of its value starts and ends.
    let one_header = configuration
        .timestamp_http_header
        .as_deref()
        .is_some_and(|timestamp| timestamp.eq_ignore_ascii_case(&configuration.signature_http_header));
    if one_header {
        for (member, stated) in [
            ("Delimiter", configuration.delimiter.is_some()),
            ("SignaturePrefix", configuration.signature_prefix.is_some()),
            ("TimestampPrefix", configuration.timestamp_prefix.is_some()),
        ] {
            if !stated {
                return Some(format!(
                    "{HMAC_AUTH_MEMBER} must state {member} when TimestampHttpHeader names the \
                     same header as SignatureHttpHeader"
                ));
            }
        }
    }
    None
}

/// Why `header` is a name this configuration may not use for `member`, or `None`
/// when it may.
fn reserved_header_fault(member: &str, header: &str) -> Option<String> {
    if !is_reserved_header(header) {
        return None;
    }
    Some(format!("{member} must not name the reserved header {header}"))
}

/// Whether `header` is one of the names an HTTP intermediary or EventBridge's own
/// edge writes ([`RESERVED_HTTP_HEADERS`], [`FORWARDED_HEADER_PREFIX`]).
#[must_use]
pub fn is_reserved_header(header: &str) -> bool {
    let lowercase = header.to_ascii_lowercase();
    RESERVED_HTTP_HEADERS.contains(&lowercase.as_str())
        || lowercase.starts_with(FORWARDED_HEADER_PREFIX)
}

/// Why the `MetadataHttpHeaders` of `configuration` are not a list this service
/// can add to an event's metadata, or `None` when they are.
///
/// How MANY it may list is the member's own modelled `@length` of at most 20
/// ("up to 20"), which the request boundary already refuses past, so what is read
/// here is what the model cannot express: which names may be listed, and that no
/// name is listed twice.
fn metadata_headers_fault(configuration: &WebhookEventsSourceConfiguration) -> Option<String> {
    let headers = configuration.metadata_http_headers.as_ref()?;
    // "Each header is added under its lowercase name", so two names differing
    // only in case are one metadata key and cannot both be listed.
    let mut seen: Vec<String> = Vec::with_capacity(headers.len());
    for header in headers {
        let lowercase = header.to_ascii_lowercase();
        if seen.contains(&lowercase) {
            return Some(format!(
                "MetadataHttpHeaders must not repeat a header name, got {header} twice"
            ));
        }
        if is_reserved_header(header) || CREDENTIAL_AND_PATH_HEADERS.contains(&lowercase.as_str()) {
            return Some(format!(
                "MetadataHttpHeaders must not list the header {header}"
            ));
        }
        if let WebhookAuthConfiguration::StaticTokenAuthConfiguration(auth) =
            &configuration.auth_configuration
        {
            if auth.token_http_header.eq_ignore_ascii_case(header) {
                return Some(format!(
                    "MetadataHttpHeaders must not list {header}, the header carrying this \
                     EventSource's static token"
                ));
            }
        }
        seen.push(lowercase);
    }
    None
}

/// `configuration` as this store keeps it: every secret member cleared, because
/// the credential lives in Secrets Manager and "EventBridge … never returns
/// [it], including from DescribeEventSource".
///
/// Keeping the stored configuration already redacted is what makes every read
/// return no secret without each read having to remember to strip one, and it is
/// also what two configurations are compared as, so a repeat create carrying the
/// same credential replays the source that credential minted.
#[must_use]
pub fn stored_webhook_configuration(
    configuration: &WebhookEventsSourceConfiguration,
) -> WebhookEventsSourceConfiguration {
    let auth_configuration = match &configuration.auth_configuration {
        WebhookAuthConfiguration::StaticTokenAuthConfiguration(auth) => {
            WebhookAuthConfiguration::StaticTokenAuthConfiguration(
                WebhookStaticTokenAuthConfiguration {
                    token_http_header: auth.token_http_header.clone(),
                    secret_value: None,
                },
            )
        }
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(_) => {
            WebhookAuthConfiguration::BasicHttpAuthConfiguration(
                WebhookBasicHttpAuthConfiguration {
                    username: None,
                    password: None,
                },
            )
        }
        WebhookAuthConfiguration::HmacAuthConfiguration(auth) => {
            WebhookAuthConfiguration::HmacAuthConfiguration(WebhookHmacAuthConfiguration {
                secret_value: None,
                ..auth.clone()
            })
        }
    };
    WebhookEventsSourceConfiguration {
        auth_configuration,
        ..configuration.clone()
    }
}

/// Whether two webhook configurations describe the same provider, authentication
/// and metadata — the stored (redacted) form of each, so the credential the
/// request carried is not what decides it.
#[must_use]
pub fn same_webhook_configuration(
    left: &WebhookEventsSourceConfiguration,
    right: &WebhookEventsSourceConfiguration,
) -> bool {
    let left = stored_webhook_configuration(left);
    let right = stored_webhook_configuration(right);
    left.role_arn == right.role_arn
        && left.kms_key_identifier == right.kms_key_identifier
        && left.metadata_http_headers == right.metadata_http_headers
        && same_deduplication(&left, &right)
        && same_log_configuration(
            left.log_configuration.as_ref(),
            right.log_configuration.as_ref(),
        )
        && same_auth_configuration(&left.auth_configuration, &right.auth_configuration)
}

/// Whether two configurations deduplicate their events the same way, presence
/// included.
fn same_deduplication(
    left: &WebhookEventsSourceConfiguration,
    right: &WebhookEventsSourceConfiguration,
) -> bool {
    let kind = |configuration: &WebhookEventsSourceConfiguration| {
        configuration
            .deduplication_configuration
            .as_ref()
            .map(|deduplication| deduplication.deduplication_type.clone())
    };
    kind(left) == kind(right)
}

/// Whether two configurations log the same way, presence included.
fn same_log_configuration(
    left: Option<&LogConfiguration>,
    right: Option<&LogConfiguration>,
) -> bool {
    let parts = |configuration: Option<&LogConfiguration>| {
        configuration.map(|configuration| {
            (
                configuration.level.clone(),
                configuration.include_payload.clone(),
            )
        })
    };
    parts(left) == parts(right)
}

/// Whether two authentication configurations are the same variant configured the
/// same way. Compared on the STORED form, so no secret member reaches it.
fn same_auth_configuration(
    left: &WebhookAuthConfiguration,
    right: &WebhookAuthConfiguration,
) -> bool {
    match (left, right) {
        (
            WebhookAuthConfiguration::StaticTokenAuthConfiguration(left),
            WebhookAuthConfiguration::StaticTokenAuthConfiguration(right),
        ) => left.token_http_header == right.token_http_header,
        (
            WebhookAuthConfiguration::BasicHttpAuthConfiguration(_),
            WebhookAuthConfiguration::BasicHttpAuthConfiguration(_),
        ) => true,
        (
            WebhookAuthConfiguration::HmacAuthConfiguration(left),
            WebhookAuthConfiguration::HmacAuthConfiguration(right),
        ) => {
            left.algorithm == right.algorithm
                && left.encoding == right.encoding
                && left.signature_http_header == right.signature_http_header
                && left.signature_prefix == right.signature_prefix
                && left.delimiter == right.delimiter
                && left.timestamp_http_header == right.timestamp_http_header
                && left.timestamp_prefix == right.timestamp_prefix
                && left.timestamp_tolerance_in_seconds == right.timestamp_tolerance_in_seconds
                && left.message_id_http_header == right.message_id_http_header
                && left.signed_message_composition == right.signed_message_composition
                && left.secret_encoding == right.secret_encoding
        }
        // Two different variants are two different ways of authenticating.
        _ => false,
    }
}

/// The credential a create stores in the EventSource's secret: the values the
/// request supplied, and a generated value for each one it omitted — "If you
/// omit it, EventBridge generates a value"
/// (`WebhookStaticTokenAuthConfiguration$SecretValue`), and the same for an HMAC
/// key and for an HTTP Basic pair.
///
/// AWS publishes no document shape for the secret itself, so the shape is this
/// emulator's OWN: a JSON object whose keys are the MODEL's own member names for
/// the values it holds, which is what lets a client that reads the secret tell
/// which value is which.
#[must_use]
pub fn created_credential(auth: &WebhookAuthConfiguration) -> String {
    match auth {
        WebhookAuthConfiguration::StaticTokenAuthConfiguration(configuration) => {
            credential_document(&[(
                STATIC_TOKEN_CREDENTIAL_MEMBER,
                configuration
                    .secret_value
                    .clone()
                    .unwrap_or_else(generated_secret_value),
            )])
        }
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(configuration) => credential_document(
            &[
                (
                    "Username",
                    configuration
                        .username
                        .clone()
                        .unwrap_or_else(generated_username),
                ),
                (
                    BASIC_HTTP_CREDENTIAL_MEMBER,
                    configuration
                        .password
                        .clone()
                        .unwrap_or_else(generated_secret_value),
                ),
            ],
        ),
        WebhookAuthConfiguration::HmacAuthConfiguration(configuration) => {
            credential_document(&[(
                HMAC_CREDENTIAL_MEMBER,
                configuration
                    .secret_value
                    .clone()
                    .unwrap_or_else(generated_secret_value),
            )])
        }
    }
}

/// Why the request's `Credential` is not one this EventSource could
/// authenticate with, or `None` when it is one (including when the request
/// carries none at all, which asks for a generated value).
///
/// "If you set a member that does not match the authentication type, EventBridge
/// returns InvalidInputException"
/// (`RotateWebhookCredentialsRequest$Credential`). The `Some` is the whole
/// `Message` of that refusal.
#[must_use]
pub fn credential_type_fault(
    auth: &WebhookAuthConfiguration,
    credential: Option<&WebhookCredential>,
) -> Option<String> {
    let expected = credential_member(auth);
    let stated = credential_variant_member(credential?);
    if stated == expected {
        return None;
    }
    Some(format!(
        "Credential.{stated} does not match this EventSource's authentication type; expected \
         Credential.{expected}"
    ))
}

/// The credential a rotation stores.
///
/// `supplied` is the value the request's own `Credential` carries — checked
/// against the authentication type by [`credential_type_fault`] before this is
/// called — or `None` for a request that carries none, which has one generated:
/// "If you supply Credential, EventBridge uses that value. Otherwise, EventBridge
/// generates one."
///
/// `username` is the one the create stored, because "For HTTP Basic
/// authentication, only the password changes. The username does not change"
/// (`RotateWebhookCredentials`) — it is read back out of the secret rather than
/// taken from the request, which carries none.
#[must_use]
pub fn rotated_credential(
    auth: &WebhookAuthConfiguration,
    supplied: Option<&str>,
    username: Option<&str>,
) -> String {
    let value = supplied
        .map(str::to_string)
        .unwrap_or_else(generated_secret_value);
    match auth {
        WebhookAuthConfiguration::BasicHttpAuthConfiguration(_) => credential_document(&[
            (
                "Username",
                username
                    .map(str::to_string)
                    .unwrap_or_else(generated_username),
            ),
            (BASIC_HTTP_CREDENTIAL_MEMBER, value),
        ]),
        _ => credential_document(&[(credential_member(auth), value)]),
    }
}

/// The JSON document a secret holds, from the member-name/value pairs it carries.
fn credential_document(values: &[(&str, String)]) -> String {
    let document: ::serde_json::Map<String, ::serde_json::Value> = values
        .iter()
        .map(|(member, value)| {
            (
                (*member).to_string(),
                ::serde_json::Value::String(value.clone()),
            )
        })
        .collect();
    ::serde_json::Value::Object(document).to_string()
}

/// The `Username` a secret document holds, for a rotation that must keep it.
/// `None` when the document holds none — a secret that was written for another
/// authentication type, or one a client has since replaced.
#[must_use]
pub fn credential_username(document: &str) -> Option<String> {
    ::serde_json::from_str::<::serde_json::Value>(document)
        .ok()?
        .get("Username")?
        .as_str()
        .map(str::to_string)
}

/// A value this service generates for a credential member the request omitted:
/// 64 hexadecimal characters from two fresh version-4 UUIDs.
///
/// Nothing of the request reaches it — a generated credential the caller could
/// predict would be no credential at all — and the width sits inside
/// `WebhookSecretValue`'s modelled `@length` of 6..512 while meeting the key
/// length an HMAC configuration documents ("The key must be 16 to 512 bytes"),
/// whether its `SecretEncoding` reads the characters as the key or decodes them
/// first.
fn generated_secret_value() -> String {
    format!(
        "{}{}",
        ::uuid::Uuid::new_v4().simple(),
        ::uuid::Uuid::new_v4().simple()
    )
}

/// A username this service generates for an HTTP Basic configuration that stated
/// none, inside `WebhookUsername`'s modelled `@pattern` `^[^:\s]+$`.
fn generated_username() -> String {
    format!("webhook-{}", ::uuid::Uuid::new_v4().simple())
}

/// A digest of the credential value one rotation supplied, which is what a retry
/// carrying the same `ClientToken` is matched against. The value itself is never
/// kept here.
#[must_use]
pub fn credential_digest(value: &str) -> String {
    use ::sha2::Digest;
    let mut digest = ::sha2::Sha256::new();
    digest.update(value.as_bytes());
    ::hex::encode(digest.finalize())
}

/// Forget the rotations that have left [`ROTATION_RATE_WINDOW`], so the count
/// below is of the window and the record cannot grow without end.
pub fn prune_rotations(rotations: &mut VecDeque<WebhookRotation>, now: SystemTime) {
    while rotations
        .front()
        .is_some_and(|rotation| elapsed_since(rotation.at, now) > ROTATION_RATE_WINDOW)
    {
        rotations.pop_front();
    }
}

/// How many of these rotations happened inside [`ROTATION_RATE_WINDOW`].
#[must_use]
pub fn rotations_in_window(rotations: &VecDeque<WebhookRotation>, now: SystemTime) -> usize {
    rotations
        .iter()
        .filter(|rotation| elapsed_since(rotation.at, now) <= ROTATION_RATE_WINDOW)
        .count()
}

/// What a rotation carrying `client_token` matches among `rotations`: the replay
/// the operation documents, the mismatch it models, or neither.
///
/// `supplied` is the value the request's own `Credential` carries, or `None` for
/// a request that asked for a GENERATED value — and no two generated values are
/// the same, so what makes such a request the same request is the token and the
/// absence of a credential rather than any digest.
#[must_use]
pub fn rotation_replay(
    rotations: &VecDeque<WebhookRotation>,
    client_token: Option<&str>,
    supplied: Option<&str>,
    now: SystemTime,
) -> RotationReplay {
    // A request that states no token is matched against nothing, the way a
    // create that states none is: there is no earlier request to be a retry of.
    let Some(client_token) = client_token else {
        return RotationReplay::Fresh;
    };
    let Some(earlier) = rotations.iter().rev().find(|rotation| {
        rotation.client_token.as_deref() == Some(client_token)
            && elapsed_since(rotation.at, now) <= ROTATION_REPLAY_WINDOW
    }) else {
        return RotationReplay::Fresh;
    };
    if earlier.credential_digest == supplied.map(credential_digest) {
        RotationReplay::Replay
    } else {
        RotationReplay::Mismatch
    }
}

/// How long ago `instant` was, measured forward so a clock that has not moved
/// reads as no time at all.
fn elapsed_since(instant: SystemTime, now: SystemTime) -> Duration {
    now.duration_since(instant).unwrap_or_default()
}
