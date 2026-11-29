// SPDX-License-Identifier: CC0-1.0

//! The MOBILE PUSH half of this service's state: a platform application, the device
//! endpoints registered against it, and the rules each of their attributes is held to.
//!
//! One concern, held apart from the rest of the store: a platform application is named by
//! an ARN of its own (`app/<platform>/<name>`), carries the push credential pair the
//! notification service issued, and owns the endpoints (`endpoint/<platform>/<app>/<id>`)
//! a publish to a device addresses. Everything that decides what those two records may
//! hold — the platform names, the credential forms, the attribute sets and the sentences a
//! bad value is refused with — lives here, beside the records it judges.
//!
//! Re-exported by [`super`], so every path a handler already uses (`crate::state::<name>`)
//! still resolves.

use super::*;

/// The prefix the resource part of a platform application's ARN carries:
/// `arn:aws:sns:<region>:<account>:app/<platform>/<name>`, from the
/// `CreatePlatformApplicationResponse$PlatformApplicationArn` doc.
pub const PLATFORM_APPLICATION_PREFIX: &str = "app/";

/// The prefix the resource part of a platform ENDPOINT's ARN carries:
/// `arn:aws:sns:<region>:<account>:endpoint/<platform>/<application>/<id>`, from the
/// `CreatePlatformEndpointResponse$EndpointArn` doc.
///
/// Shared, because "is this string the ARN of a platform endpoint?" is asked both by
/// `Subscribe`'s `application` protocol and by the mobile-push operations that act on
/// an endpoint directly.
pub const PLATFORM_ENDPOINT_PREFIX: &str = "endpoint/";

/// A platform application's ARN, for the mobile push platform `platform` (`ADM`,
/// `APNS`, `APNS_SANDBOX`, `GCM`) and the application's `name`.
pub fn platform_application_arn(region: &str, platform: &str, name: &str) -> String {
    ::emulator_server::emulator_arn(
        "sns",
        region,
        &format!("{PLATFORM_APPLICATION_PREFIX}{platform}/{name}"),
    )
}

/// "The credential received from the notification service"
/// (`SetPlatformApplicationAttributesInput$Attributes` doc): the secret of the push
/// credential pair, which every platform's own doc clause names.
pub const PLATFORM_CREDENTIAL_ATTRIBUTE: &str = "PlatformCredential";

/// "The principal received from the notification service"
/// (`SetPlatformApplicationAttributesInput$Attributes` doc): the public half of the
/// push credential pair, which the GCM clause of that doc has none of.
pub const PLATFORM_PRINCIPAL_ATTRIBUTE: &str = "PlatformPrincipal";

/// The platform-application attributes a caller WRITES and SNS never reads back.
///
/// `PlatformCredential` is "the credential received from the notification service"
/// and `PlatformPrincipal` "the principal received from the notification service"
/// (`SetPlatformApplicationAttributesInput$Attributes` doc) — the secret half of the
/// push credential pair. Every reporting path goes through
/// [`PlatformApplicationRecord::reported_attributes`], so a stored credential is
/// never published back to a caller.
pub const PLATFORM_CREDENTIAL_ATTRIBUTE_NAMES: &[&str] =
    &[PLATFORM_CREDENTIAL_ATTRIBUTE, PLATFORM_PRINCIPAL_ATTRIBUTE];

/// Whether `name` names one of the write-only credential attributes listed on
/// [`PLATFORM_CREDENTIAL_ATTRIBUTE_NAMES`].
pub fn is_platform_credential_attribute(name: &str) -> bool {
    PLATFORM_CREDENTIAL_ATTRIBUTE_NAMES.contains(&name)
}

/// The attribute names SNS defines for a platform application, from the
/// `SetPlatformApplicationAttributesInput$Attributes` doc: the credential pair, the
/// four `Event*` topics an endpoint lifecycle event is published to, the two feedback
/// role ARNs with their sample rate, and the two APNs token-based `ApplePlatform*`
/// names. SNS refuses any other name, and so does this emulator: the closed set is
/// also what stops a caller inventing fresh attribute names to grow one application
/// record for ever.
///
/// The names `GetPlatformApplicationAttributes` reports and no caller writes
/// (`AppleCertificateExpiryDate`, `AuthenticationMethod`) are deliberately NOT here:
/// the service derives those from the credential material it was given.
pub const PLATFORM_APPLICATION_ATTRIBUTE_NAMES: &[&str] = &[
    "ApplePlatformBundleID",
    "ApplePlatformTeamID",
    PLATFORM_APPLICATION_ENABLED_ATTRIBUTE,
    "EventDeliveryFailure",
    "EventEndpointCreated",
    "EventEndpointDeleted",
    "EventEndpointUpdated",
    "FailureFeedbackRoleArn",
    PLATFORM_CREDENTIAL_ATTRIBUTE,
    PLATFORM_PRINCIPAL_ATTRIBUTE,
    "SuccessFeedbackRoleArn",
    "SuccessFeedbackSampleRate",
];

/// Whether SNS sends notifications through this platform application: the
/// application's counterpart of [`ENDPOINT_ENABLED_ATTRIBUTE`], spelled the same way
/// and carrying the same two words. An application SNS has just registered is
/// ENABLED, so the create writes the flag and every report of the application carries
/// it.
pub const PLATFORM_APPLICATION_ENABLED_ATTRIBUTE: &str = ENDPOINT_ENABLED_ATTRIBUTE;

/// Whether `name` is an attribute SNS defines for a platform application.
pub fn is_platform_application_attribute(name: &str) -> bool {
    PLATFORM_APPLICATION_ATTRIBUTE_NAMES.contains(&name)
}

/// The platform-application attributes an attribute WRITE does not take from its
/// caller: the ones SNS reports for an application and maintains itself.
///
/// The delivery flag is one. `SetPlatformApplicationAttributesInput$Attributes`
/// enumerates what that call writes — the credential pair, the four event topics, the
/// two feedback roles with their sample rate and the two APNs identifiers — and the flag
/// is in none of those clauses: SNS is what moves it, clearing it when the notification
/// service rejects the application's credentials.
///
/// The REGISTRATION is the exception, and its own recorded behaviour says so: a create
/// carrying the flag persists the value it carried, because that is the INITIAL value of
/// a record SNS is minting rather than a change to one it already maintains. So this
/// list belongs to the write, not to the attribute catalog.
///
/// Recorded evidence: an attribute write carrying the delivery flag is SERVED, and the
/// application still reports the value the service holds — so the name is accepted (it
/// is one SNS defines for an application) and the caller's value is not written.
pub const PLATFORM_APPLICATION_ATTRIBUTES_A_WRITE_DOES_NOT_TAKE: &[&str] =
    &[PLATFORM_APPLICATION_ENABLED_ATTRIBUTE];

/// Whether `name` is a platform-application attribute an attribute write does not take
/// from its caller ([`PLATFORM_APPLICATION_ATTRIBUTES_A_WRITE_DOES_NOT_TAKE`]).
pub fn platform_application_attribute_is_the_services_own(name: &str) -> bool {
    PLATFORM_APPLICATION_ATTRIBUTES_A_WRITE_DOES_NOT_TAKE.contains(&name)
}

/// The entries of a caller's platform-application attribute map an attribute write
/// APPLIES: every one except the names the service maintains itself
/// ([`platform_application_attribute_is_the_services_own`]).
pub fn platform_application_attributes_a_write_applies(
    attributes: &HashMap<String, String>,
) -> impl Iterator<Item = (String, String)> + '_ {
    attributes
        .iter()
        .filter(|(name, _)| !platform_application_attribute_is_the_services_own(name))
        .map(|(name, value)| (name.clone(), value.clone()))
}

/// The name a refusal gives a platform application record, for the shared
/// attribute-map ceiling ([`attribute_bytes_refusal`]).
pub const PLATFORM_APPLICATION_RECORD: &str = "a platform application";

/// The push notification services a platform application may target, each spelled as
/// its documentation spells it.
///
/// `CreatePlatformApplicationInput$Platform` names ADM, APNS, APNS_SANDBOX and GCM,
/// and the operation's own doc adds the per-platform credential clauses for Baidu,
/// MPNS and WNS; a value that names none of them names no notification service SNS
/// registers an application with. A request's value is resolved against this list
/// without regard to case ([`canonical_platform_name`]), so a service is the same
/// service whichever case a client spelled its name in, and the entry here — not the
/// spelling the request used — is what the application's ARN and record carry.
pub const PLATFORM_NAMES: &[&str] = &[
    "ADM",
    "APNS",
    "APNS_SANDBOX",
    "Baidu",
    "GCM",
    "MPNS",
    "WNS",
];

/// The entry of [`PLATFORM_NAMES`] `platform` names, or `None` when it names none of
/// them.
///
/// One platform is one application namespace: resolving the request's value to the
/// documented spelling is what keeps two spellings of one service from addressing two
/// records under two ARNs.
pub fn canonical_platform_name(platform: &str) -> Option<&'static str> {
    PLATFORM_NAMES
        .iter()
        .copied()
        .find(|known| known.eq_ignore_ascii_case(platform))
}

/// Whether `platform` names one of the push notification services listed on
/// [`PLATFORM_NAMES`].
pub fn is_platform_name(platform: &str) -> bool {
    canonical_platform_name(platform).is_some()
}

/// The push services whose credential pair carries NO principal: "For GCM (Firebase
/// Cloud Messaging), there is no PlatformPrincipal"
/// (`SetPlatformApplicationAttributesInput$Attributes` doc), where every other
/// platform's clause names one.
pub const PLATFORMS_WITHOUT_A_PRINCIPAL: &[&str] = &["GCM"];

/// Whether the credential pair of `platform` carries a principal beside its
/// credential — true for every service except those on
/// [`PLATFORMS_WITHOUT_A_PRINCIPAL`].
pub fn platform_takes_a_principal(platform: &str) -> bool {
    !PLATFORMS_WITHOUT_A_PRINCIPAL
        .iter()
        .any(|known| known.eq_ignore_ascii_case(platform))
}

/// The sentence SNS refuses credential material a platform cannot authenticate with:
/// the member the material arrived in and the reason it was not usable, with none of
/// the (secret) material echoed back.
pub const INVALID_PLATFORM_CREDENTIALS_REFUSAL: &str =
    "Invalid parameter: Attributes Reason: Platform credentials are invalid";

/// The opening of a PEM-encoded block, the form the certificate and private-key
/// credential material of a push service is carried in (RFC 7468's `-----BEGIN
/// <label>-----` encapsulation boundary).
pub(super) const PEM_BLOCK_OPENING: &str = "-----BEGIN ";

/// The push services whose `PlatformCredential` is a private key: "For APNS and
/// APNS_SANDBOX using certificate credentials, PlatformPrincipal is SSL certificate
/// and PlatformCredential is private key. For APNS and APNS_SANDBOX using token
/// credentials, PlatformPrincipal is signing key ID and PlatformCredential is signing
/// key. … For MPNS, PlatformPrincipal is TLS certificate and PlatformCredential is
/// private key" (`CreatePlatformApplication` doc) — a key, whichever credential type
/// the application uses, so the material is PEM-encoded.
pub const PLATFORMS_WITH_A_KEY_CREDENTIAL: &[&str] = &["APNS", "APNS_SANDBOX", "MPNS"];

/// The push service whose `PlatformCredential` is an API key or a key FILE: "For GCM
/// (Firebase Cloud Messaging) using key credentials … The PlatformCredential is API
/// key. For GCM (Firebase Cloud Messaging) using token credentials … The
/// PlatformCredential is a JSON formatted private key file"
/// (`CreatePlatformApplication` doc).
pub const PLATFORM_WITH_AN_API_KEY_CREDENTIAL: &str = "GCM";

/// The opening of the API key the notification service's console issues, and the
/// length it issues one with: Google publishes an API key as a 39-character URL-safe
/// string beginning `AIza` (the form every key in the Google Cloud console's
/// credentials page takes), which is the `API key` the GCM key-credential clause of
/// the `CreatePlatformApplication` doc names.
///
/// The form is what makes the clause checkable at all: the doc names TWO credential
/// types for that platform, an API key and "a JSON formatted private key file", and a
/// value that is neither is material the notification service has no key in — which is
/// why presence alone cannot be the rule here, where it is the rule for a platform
/// whose clause names an opaque secret.
pub(super) const API_KEY_PREFIX: &str = "AIza";

/// The length of the API key described on [`API_KEY_PREFIX`].
pub(super) const API_KEY_LEN: usize = 39;

/// Whether `value` has the form of the API key the notification service's console
/// issues ([`API_KEY_PREFIX`]).
pub(super) fn is_api_key(value: &str) -> bool {
    value.len() == API_KEY_LEN
        && value.starts_with(API_KEY_PREFIX)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether `credential` could be the artifact `platform`'s documented credential type
/// is, and so material that platform could authenticate a notification with.
///
/// Checked where the credential type has a PUBLISHED form — a PEM-encoded key for the
/// services on [`PLATFORMS_WITH_A_KEY_CREDENTIAL`], and an API key or a JSON key file
/// for [`PLATFORM_WITH_AN_API_KEY_CREDENTIAL`]. For a service whose clause names an
/// opaque secret instead (a client secret, a secret key), the material has no form to
/// read, so anything the caller holds is material only that service can judge.
pub(super) fn platform_credential_is_usable(platform: &str, credential: &str) -> bool {
    if PLATFORMS_WITH_A_KEY_CREDENTIAL
        .iter()
        .any(|known| known.eq_ignore_ascii_case(platform))
    {
        return credential.contains(PEM_BLOCK_OPENING);
    }
    if PLATFORM_WITH_AN_API_KEY_CREDENTIAL.eq_ignore_ascii_case(platform) {
        return is_api_key(credential) || json_object(credential).is_some();
    }
    true
}

/// The refusal for the credential material `attributes` offers for `platform`, or
/// `None` when that platform could authenticate with it.
///
/// Two clauses, both from the per-platform credential clauses of the
/// `CreatePlatformApplication` doc. The pair has to be THERE: "You must specify
/// PlatformPrincipal and PlatformCredential attributes when using the
/// CreatePlatformApplication action", with the principal the exception those clauses
/// state ([`PLATFORMS_WITHOUT_A_PRINCIPAL`]) and a blank value offering nothing to
/// authenticate with, so it counts as absent. And the credential has to BE the
/// artifact the platform's credential type names ([`platform_credential_is_usable`]):
/// a value that could not be that artifact is credential material no push service
/// would accept, whoever holds it.
pub fn platform_credential_refusal(
    platform: &str,
    attributes: &HashMap<String, String>,
) -> Option<String> {
    let offered = |name: &str| {
        attributes
            .get(name)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    };
    let usable = offered(PLATFORM_CREDENTIAL_ATTRIBUTE)
        .is_some_and(|credential| platform_credential_is_usable(platform, credential))
        && (!platform_takes_a_principal(platform)
            || offered(PLATFORM_PRINCIPAL_ATTRIBUTE).is_some());
    (!usable).then(|| INVALID_PLATFORM_CREDENTIALS_REFUSAL.to_string())
}

/// The longest platform application name SNS accepts: "must be between 1 and 256
/// characters long" (`CreatePlatformApplicationInput$Name` doc).
pub const MAX_PLATFORM_APPLICATION_NAME_LEN: usize = 256;

/// Whether `name` satisfies the name rule SNS documents for a platform application:
/// "Application names must be made up of only uppercase and lowercase ASCII letters,
/// numbers, underscores, hyphens, and periods, and must be between 1 and 256
/// characters long" (`CreatePlatformApplicationInput$Name` doc) — the topic name rule
/// plus the period, which a topic name takes only as the FIFO suffix.
pub fn platform_application_name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PLATFORM_APPLICATION_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// The sentence SNS refuses an unacceptable platform application name with: the member
/// the name arrived in and the documented rule it failed, with none of the name echoed
/// back — the same shape as every other `Reason:` clause of this service.
pub const INVALID_PLATFORM_APPLICATION_NAME_REFUSAL: &str =
    "Invalid parameter: Name Reason: Application names must be made up of only uppercase \
     and lowercase ASCII letters, numbers, underscores, hyphens, and periods, and must be \
     between 1 and 256 characters long";

/// The sentence SNS refuses a platform that names no push notification service it
/// registers an application with: the member, and a reason naming the value that was
/// not one of them — the value is the push service's own name, so a caller reading the
/// refusal is told which name it is that SNS does not serve.
///
/// Recorded evidence: `CreatePlatformApplication` for a platform that names no push
/// service answers `400 InvalidParameter` with exactly this sentence.
pub fn unsupported_platform_refusal(platform: &str) -> String {
    format!("Invalid parameter: Platform Reason: {platform} is not supported")
}

/// One platform application object of the calling account, as
/// `CreatePlatformApplication` registered it.
#[derive(Debug, Clone)]
pub struct PlatformApplicationRecord {
    /// The application's ARN, as [`platform_application_arn`] spells it: the key this
    /// record is held under, and what every mobile-push call names it by.
    pub arn: String,
    /// The push notification service this application targets (`ADM`, `APNS`,
    /// `APNS_SANDBOX`, `GCM`, …), as the request that created it spelled it.
    pub platform: String,
    /// The application name the request that created it carried.
    pub name: String,
    /// The application's attributes, as the create and the attribute write left them
    /// — including the write-only credential material, which
    /// [`Self::reported_attributes`] withholds from every report. Bounded by
    /// [`MAX_ATTRIBUTE_BYTES_PER_RECORD`], like every other attribute map here.
    pub attributes: HashMap<String, String>,
    pub created_at: SystemTime,
}

impl PlatformApplicationRecord {
    /// The attributes a report of this application carries: every attribute the
    /// record holds except the write-only credential material named on
    /// [`PLATFORM_CREDENTIAL_ATTRIBUTE_NAMES`].
    pub fn reported_attributes(&self) -> HashMap<String, String> {
        self.attributes
            .iter()
            .filter(|(name, _)| !is_platform_credential_attribute(name))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }
}

/// A device endpoint's ARN: the endpoint resource of the platform application named by
/// `platform` and `application`, plus the id that tells one of its devices from
/// another.
pub fn platform_endpoint_arn(
    region: &str,
    platform: &str,
    application: &str,
    endpoint_id: &str,
) -> String {
    ::emulator_server::emulator_arn(
        "sns",
        region,
        &format!("{PLATFORM_ENDPOINT_PREFIX}{platform}/{application}/{endpoint_id}"),
    )
}

/// The attribute names SNS defines for a device endpoint, from the
/// `GetEndpointAttributesResponse$Attributes` doc: "CustomUserData – arbitrary user
/// data to associate with the endpoint … Enabled – flag that enables/disables delivery
/// to the endpoint … Token – device token, also referred to as a registration id".
pub const ENDPOINT_ATTRIBUTE_NAMES: &[&str] = &[
    ENDPOINT_CUSTOM_USER_DATA_ATTRIBUTE,
    ENDPOINT_ENABLED_ATTRIBUTE,
    ENDPOINT_TOKEN_ATTRIBUTE,
];

/// The arbitrary user data an endpoint's owner associated with it.
pub const ENDPOINT_CUSTOM_USER_DATA_ATTRIBUTE: &str = "CustomUserData";

/// Whether SNS delivers a notification to the endpoint. SNS sets it to `false` when
/// the notification service reports the endpoint invalid, so an endpoint nobody has
/// disabled is enabled.
pub const ENDPOINT_ENABLED_ATTRIBUTE: &str = "Enabled";

/// The device token the notification service issued for the endpoint's device: the
/// value [`PlatformEndpointRecord::token`] holds.
pub const ENDPOINT_TOKEN_ATTRIBUTE: &str = "Token";

/// The push service whose endpoints carry a channel and a user of their own: "When
/// using CreatePlatformEndpoint with Baidu, two attributes must be provided: ChannelId
/// and UserId" (`CreatePlatformEndpoint` doc), where every other platform's endpoint
/// takes only the names on [`ENDPOINT_ATTRIBUTE_NAMES`].
pub const PLATFORM_WITH_CHANNEL_ENDPOINTS: &str = "Baidu";

/// The two extra attribute names an endpoint of [`PLATFORM_WITH_CHANNEL_ENDPOINTS`]
/// carries, from the same doc sentence.
pub const CHANNEL_ENDPOINT_ATTRIBUTE_NAMES: &[&str] = &["ChannelId", "UserId"];

/// Whether `name` is an attribute SNS defines for a device endpoint of a platform
/// application targeting `platform`: the names every endpoint takes
/// ([`ENDPOINT_ATTRIBUTE_NAMES`]), and for [`PLATFORM_WITH_CHANNEL_ENDPOINTS`] the two
/// its own endpoints carry beside them.
///
/// SNS refuses any other name, and so does this emulator: the closed set is also what
/// stops a caller inventing fresh attribute names to grow one endpoint record for ever.
pub fn is_endpoint_attribute(platform: &str, name: &str) -> bool {
    ENDPOINT_ATTRIBUTE_NAMES.contains(&name)
        || (platform.eq_ignore_ascii_case(PLATFORM_WITH_CHANNEL_ENDPOINTS)
            && CHANNEL_ENDPOINT_ATTRIBUTE_NAMES.contains(&name))
}

/// The name a refusal gives a device endpoint record, for the shared attribute-map
/// ceiling ([`attribute_bytes_refusal`]).
pub const ENDPOINT_RECORD: &str = "an endpoint";

/// The most bytes of `CustomUserData` an endpoint may carry: "The data must be in UTF-8
/// format and less than 2KB" (`CreatePlatformEndpointInput$CustomUserData` doc) — LESS
/// than 2 KiB, so the most it holds is one byte under that.
pub const MAX_ENDPOINT_CUSTOM_USER_DATA_BYTES: usize = 2 * 1024 - 1;

/// The refusal for user data that crosses [`MAX_ENDPOINT_CUSTOM_USER_DATA_BYTES`], or
/// `None` when an endpoint may carry it. Worded like this service's other
/// size refusals: the member, the ceiling, and the size the request offered — never the
/// data itself.
pub fn custom_user_data_refusal(data: &str) -> Option<String> {
    let held = data.len();
    (held > MAX_ENDPOINT_CUSTOM_USER_DATA_BYTES).then(|| {
        format!(
            "Invalid parameter: CustomUserData - at most \
             {MAX_ENDPOINT_CUSTOM_USER_DATA_BYTES} bytes: {held}"
        )
    })
}

/// The sentence SNS refuses a registration that re-uses a device token under DIFFERENT
/// attributes with: the endpoint that already holds the token, and the reason the second
/// registration is not the idempotent one.
///
/// "The CreatePlatformEndpoint action is idempotent, so if the requester already owns an
/// endpoint with the same device token and attributes, that endpoint's ARN is returned
/// without creating a new endpoint" (`CreatePlatformEndpoint` doc) — the same token
/// under other attributes is therefore a conflict rather than a second endpoint, and the
/// sentence names the held endpoint so the caller can read or update it.
pub fn endpoint_token_conflict_refusal(endpoint_arn: &str) -> String {
    format!(
        "Invalid parameter: Token Reason: Endpoint {endpoint_arn} already exists with \
         the same Token, but different attributes."
    )
}

/// One device endpoint of a platform application: the device a mobile push
/// notification is addressed to, as a registration call recorded it.
#[derive(Debug, Clone)]
pub struct PlatformEndpointRecord {
    /// The endpoint's own ARN, in the form [`platform_endpoint_arn`] builds — also
    /// this record's key in
    /// [`ComAmazonawsSnsAmazonsimplenotificationserviceState::platform_endpoints`].
    pub arn: String,
    /// The ARN of the platform application the endpoint belongs to, in the form
    /// [`platform_application_arn`] builds.
    pub platform_application_arn: String,
    /// The device token the notification service issued for the device, which is what
    /// identifies the device to that service.
    pub token: String,
    /// The endpoint's attributes, as `GetEndpointAttributes` reports them. Bounded by
    /// [`MAX_ATTRIBUTE_BYTES_PER_RECORD`], like every other caller-sized attribute map
    /// here.
    pub attributes: HashMap<String, String>,
    pub created_at: SystemTime,
}

impl PlatformEndpointRecord {
    /// The attributes a report of this endpoint carries: the device token the record
    /// holds, the delivery flag, and whatever user data its owner associated with it.
    ///
    /// Shared by every report of an endpoint — the single read and the listing of an
    /// application's endpoints — because what an endpoint's attributes are does not
    /// depend on which call asked for them (`Endpoint$Attributes` is the same map
    /// `GetEndpointAttributes` answers with). The token comes from the record's own
    /// field rather than from the attribute map beside it, so one value has one
    /// source; an endpoint nobody has disabled reports delivery ENABLED, since "Amazon
    /// SNS will set this to false when a notification service indicates to Amazon SNS
    /// that the endpoint is invalid" (`GetEndpointAttributes` doc).
    pub fn reported_attributes(&self) -> HashMap<String, String> {
        let mut attributes = self.attributes.clone();
        attributes.insert(ENDPOINT_TOKEN_ATTRIBUTE.to_string(), self.token.clone());
        attributes
            .entry(ENDPOINT_ENABLED_ATTRIBUTE.to_string())
            .or_insert_with(|| attribute_flag(true));
        attributes
    }
}
