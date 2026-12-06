// SPDX-License-Identifier: CC0-1.0

//! The secret MATERIAL a session's references stand on: the certificates a start installs in
//! the session it is about to create, and the credentials a proxy of that session is reached
//! with.
//!
//! A session's `certificates` and the `basicAuth` of its `proxyConfiguration` carry no
//! material of their own — each is the ARN of a Secrets Manager secret the CALLER holds the
//! material in — so the material is READ out of the service that holds it ([`secret_value`],
//! `GetSecretValue` over the in-process callback into this same emulator, with the one client
//! and the one Region reading this crate makes of a secret ARN,
//! [`super::resource_api_keys`]), and checked BEFORE a session is created:
//!
//! * a certificate secret has to hold PEM-encoded X.509 certificates, and the clock has to lie
//!   inside the validity window of every certificate it holds — a certificate whose window has
//!   closed, one whose window has not opened yet and material that is no certificate at all
//!   are all unusable as the session's trust anchor
//!   ([`certificate_authorities_in`]);
//! * a proxy credential secret has to hold "a JSON object with `username` and `password`
//!   string fields that meet validation requirements", with the characters and the length each
//!   field is published with (source: smithy_query query="shape" shape="BasicAuth")
//!   ([`basic_auth_in`]).
//!
//! Material that fails one of those checks refuses the START: the session is never created, so
//! a client that mis-populated a secret is told so instead of being handed a healthy-looking
//! session that would run with no usable TLS material. The reading is what a session STANDS
//! ON, which is why it happens before any session state is allocated — and what one start may
//! spend on it is bounded here ([`MAX_SECRETS_READ_PER_START`]), because every reference costs
//! one read of the service holding it.
//!
//! What the reading YIELDS for a usable certificate secret is the certificate authorities the
//! session TRUSTS ([`InstalledAuthorities`]): the code interpreter plane installs them in the
//! session's own trust store ([`super::code_interpreter_trust_store`]), so code running in the
//! session verifies TLS against the authorities the caller provisioned.
//!
//! # A secret this emulator cannot read
//!
//! Only material that was READ is checked. A reference the holding service answers nothing for
//! — no such secret, no permission to read it, no Secrets Manager mounted beside this service —
//! carries no material to check, so it neither refuses the start nor installs an authority:
//! whether a session may stand on a secret the caller cannot read is the PERMISSION-and-existence
//! question that service's own `GetSecretValue` decides (`secretsmanager:GetSecretValue` is the
//! permission the member's own documentation names), and this reading decides only what the
//! material IS. That answer is asserted by its own row of
//! `tests/all/session_secret_material.rs`, so it is a stated behaviour rather than a gap.

use std::time::SystemTime;

use crate::ops::types::{
    Certificate, CertificateLocation, Proxy, ProxyConfiguration, ProxyCredentials,
};

/// The pre-encapsulation boundary a PEM certificate message opens with, and the
/// post-encapsulation boundary it closes with (RFC 7468 section 5.1).
const CERTIFICATE_PEM_BEGIN: &str = "-----BEGIN CERTIFICATE-----";
/// See [`CERTIFICATE_PEM_BEGIN`].
const CERTIFICATE_PEM_END: &str = "-----END CERTIFICATE-----";

/// The characters `BasicAuth`'s `username` is published with, `^[a-zA-Z0-9@._+=\-]+$`, and the
/// ones its `password` is published with, `^[a-zA-Z0-9@._+=\-!#$%&*]+$` (source: smithy_query
/// query="shape" shape="BasicAuth").
const USERNAME_EXTRA_CHARACTERS: &str = "@._+=-";
/// See [`USERNAME_EXTRA_CHARACTERS`].
const PASSWORD_EXTRA_CHARACTERS: &str = "@._+=-!#$%&*";

/// The most characters either field may carry: "Both fields have a maximum length of 256
/// characters" (same source).
const MAX_BASIC_AUTH_FIELD_CHARACTERS: usize = 256;

/// The fixed text every refusal of certificate material opens with, before the clause that says
/// what the material is not: setting the session's certificate up is the step that failed, and
/// the certificate CONFIG is what the caller has to go back to.
const CERTIFICATE_SETUP_REFUSAL: &str =
    "Failed to set up certificate. Validate your certificate config: ";

/// Likewise for proxy credentials: the step that failed is setting the browser's proxy up —
/// `proxyConfiguration` is a member of the browser start alone (source: smithy_query
/// query="operation" operation="StartBrowserSession,StartCodeInterpreterSession"), so no other
/// session plane reaches this text.
const PROXY_SETUP_REFUSAL: &str = "Failed to set up browser proxy: ";

/// The certificate authorities a session installs, in the order its `certificates` referenced
/// them: the PEM message of each certificate the referenced secrets held.
pub type InstalledAuthorities = Vec<String>;

/// Why no session may be created for a request: the material one of its references holds
/// cannot be used for what the session needs it for.
///
/// Carries the member that referenced it and the whole sentence, so the two start operations
/// only decide which of their own modelled errors each travels in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusableSecretMaterial {
    /// The request member the unusable reference is, as a `fieldList` entry names one.
    pub member: String,
    pub message: String,
}

/// What a certificate secret's material is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateMaterialFault {
    /// The value holds no PEM-encoded X.509 certificate at all, or holds PEM that does not
    /// decode as one.
    NotACertificate,
    /// The certificate's validity window has not opened yet, at the instant carried.
    NotYetValid(SystemTime),
    /// The certificate's validity window has closed, at the instant carried.
    Expired(SystemTime),
}

/// What a proxy credential secret's material is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasicAuthMaterialFault {
    /// The value is no JSON object.
    NotAJsonObject,
    /// The object states no `username` string, or states an empty one.
    NoUsername,
    /// The object states no `password` string, or states an empty one.
    NoPassword,
    /// The `username` carries a character or a length the member is not published with.
    UsernameRefused,
    /// Likewise for the `password`.
    PasswordRefused,
}

/// The most secrets ONE start reads the material of.
///
/// The published bounds put a start's references at 205 at most — `certificates` is 1..200
/// entries (source: smithy_query query="shape" shape="Certificates") and
/// `ProxyConfiguration$proxies` is 1..5 (source: smithy_query query="shape"
/// shape="ProxyConfiguration") — so this ceiling is above every start the model admits. It is
/// stated in HOST code all the same: each reference costs one read of the service holding it,
/// and what one request may spend is decided here rather than by the request.
pub const MAX_SECRETS_READ_PER_START: usize = 256;

/// Read and check every secret the start of a session references, and answer the certificate
/// authorities a usable certificate secret installs.
///
/// `certificates` and `proxy` are the request's own members; `request_region` is the Region the
/// request was signed for, which addresses the holding service for a secret ARN naming none.
/// What is answered is held to what one session's trust store may hold
/// ([`super::within_store_ceilings`]), because the material is the caller's, and how many
/// secrets are read at all is held to [`MAX_SECRETS_READ_PER_START`].
///
/// Call it with NO state guard held — it awaits.
pub async fn session_secret_material(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    request_region: &str,
    certificates: Option<&[Certificate]>,
    proxy: Option<&ProxyConfiguration>,
) -> Result<InstalledAuthorities, UnusableSecretMaterial> {
    let now = SystemTime::now();
    let mut installed: InstalledAuthorities = Vec::new();
    let mut read = 0usize;
    for (position, certificate) in certificates.unwrap_or_default().iter().enumerate() {
        if read >= MAX_SECRETS_READ_PER_START {
            break;
        }
        let CertificateLocation::secretsManager(location) = &certificate.location;
        let secret_arn = location.secret_arn.as_str();
        read = read.saturating_add(1);
        let Some(value) = secret_value(ctx, request_region, secret_arn).await else {
            continue;
        };
        match certificate_authorities_in(&value, now) {
            Ok(authorities) => installed.extend(authorities),
            Err(fault) => {
                return Err(UnusableSecretMaterial {
                    member: certificate_member_path(position),
                    message: certificate_refusal(secret_arn, fault),
                });
            }
        }
    }
    for (position, secret_arn) in proxy_credential_secrets(proxy) {
        if read >= MAX_SECRETS_READ_PER_START {
            break;
        }
        read = read.saturating_add(1);
        let Some(value) = secret_value(ctx, request_region, &secret_arn).await else {
            continue;
        };
        if let Err(fault) = basic_auth_in(&value) {
            return Err(UnusableSecretMaterial {
                member: basic_auth_member_path(position),
                message: basic_auth_refusal(fault),
            });
        }
    }
    Ok(super::within_store_ceilings(installed))
}

/// Every proxy of `proxy` that is reached with HTTP Basic credentials, as `(position of the
/// proxy, the secret holding them)`.
///
/// `Proxy` and `ProxyCredentials` are unions whose only member is the external proxy and basic
/// authentication, so a proxy with no `credentials` is reached "without authentication (useful
/// for IP-allowlisted proxies)" and references no secret at all.
fn proxy_credential_secrets(proxy: Option<&ProxyConfiguration>) -> Vec<(usize, String)> {
    let Some(configuration) = proxy else {
        return Vec::new();
    };
    let mut held = Vec::new();
    for (position, Proxy::externalProxy(external)) in configuration.proxies.iter().enumerate() {
        if let Some(ProxyCredentials::basicAuth(basic)) = external.credentials.as_ref() {
            held.push((position, basic.secret_arn.clone()));
        }
    }
    held
}

/// The value the secret `secret_arn` holds, as TEXT, and `None` when this emulator could read
/// none.
///
/// A secret carries either a string value or binary bytes, and certificate material is text
/// either way, so bytes that are text are read as the material they carry.
async fn secret_value(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    request_region: &str,
    secret_arn: &str,
) -> Option<String> {
    let region = super::resource_api_keys::holding_region(secret_arn, request_region);
    let answer = super::resource_api_keys::secrets_manager_client(ctx.callback(), region)
        .get_secret_value()
        .secret_id(secret_arn)
        .send()
        .await
        .ok()?;
    if let Some(held) = answer.secret_string() {
        return Some(held.to_string());
    }
    answer
        .secret_binary()
        .and_then(|bytes| String::from_utf8(bytes.as_ref().to_vec()).ok())
}

/// The certificate authorities the material `value` holds, or why it holds none this session
/// can stand on.
///
/// The PEM framing and the DER inside it are decoded by the `x509-cert` parser rather than by
/// anything here, so the validity window read against `now` is the certificate's OWN. Every
/// certificate the material frames is checked: material framing one usable and one unusable
/// certificate is unusable, because the session would otherwise install an anchor that cannot
/// verify anything.
pub fn certificate_authorities_in(
    value: &str,
    now: SystemTime,
) -> Result<InstalledAuthorities, CertificateMaterialFault> {
    use ::x509_cert::der::DecodePem;

    let material = certificate_material_of(value);
    let messages = certificate_messages_in(&material);
    if messages.is_empty() {
        return Err(CertificateMaterialFault::NotACertificate);
    }
    for message in &messages {
        let read = ::x509_cert::Certificate::from_pem(message.as_bytes())
            .map_err(|_unreadable| CertificateMaterialFault::NotACertificate)?;
        let validity = &read.tbs_certificate.validity;
        let not_before = validity.not_before.to_system_time();
        let not_after = validity.not_after.to_system_time();
        if now < not_before {
            return Err(CertificateMaterialFault::NotYetValid(not_before));
        }
        if now > not_after {
            return Err(CertificateMaterialFault::Expired(not_after));
        }
    }
    Ok(messages)
}

/// Where the certificate material is in a secret's value: the first string a JSON document in
/// it states that frames a certificate, which is how a secret holding several fields carries
/// one, else the value ITSELF, which is how a secret holding only a certificate carries it.
///
/// The document is read first because the value of a secret that carries a certificate as one
/// of its fields frames that certificate only once the document has been decoded — its line
/// breaks are escaped until then.
///
/// Answers the value unchanged when neither applies, so what is reported is that the value
/// holds no certificate rather than that this reading looked in the wrong place.
fn certificate_material_of(value: &str) -> String {
    if let Ok(::serde_json::Value::Object(document)) = ::serde_json::from_str(value) {
        if let Some(held) = document
            .values()
            .filter_map(::serde_json::Value::as_str)
            .find(|held| held.contains(CERTIFICATE_PEM_BEGIN))
        {
            return held.to_string();
        }
    }
    value.to_string()
}

/// Each PEM CERTIFICATE message `material` frames, in the order it frames them.
///
/// The scan is the FRAMING only — it finds each message's begin and end boundary — so nothing
/// here looks inside a certificate: that is the parser's work. A begin boundary with no end
/// boundary after it frames no message.
fn certificate_messages_in(material: &str) -> Vec<String> {
    let mut held = Vec::new();
    let mut rest = material;
    while let Some(start) = rest.find(CERTIFICATE_PEM_BEGIN) {
        let after_start = &rest[start..];
        let Some(end) = after_start.find(CERTIFICATE_PEM_END) else {
            break;
        };
        let end = end + CERTIFICATE_PEM_END.len();
        held.push(after_start[..end].to_string());
        rest = &after_start[end..];
    }
    held
}

/// Check the proxy credentials the material `value` holds.
pub fn basic_auth_in(value: &str) -> Result<(), BasicAuthMaterialFault> {
    let Ok(::serde_json::Value::Object(document)) = ::serde_json::from_str(value) else {
        return Err(BasicAuthMaterialFault::NotAJsonObject);
    };
    let field = |name: &str| {
        document
            .get(name)
            .and_then(::serde_json::Value::as_str)
            .filter(|held| !held.is_empty())
            .map(str::to_string)
    };
    let username = field("username").ok_or(BasicAuthMaterialFault::NoUsername)?;
    let password = field("password").ok_or(BasicAuthMaterialFault::NoPassword)?;
    if !published_field(&username, USERNAME_EXTRA_CHARACTERS) {
        return Err(BasicAuthMaterialFault::UsernameRefused);
    }
    if !published_field(&password, PASSWORD_EXTRA_CHARACTERS) {
        return Err(BasicAuthMaterialFault::PasswordRefused);
    }
    Ok(())
}

/// Whether `field` carries only characters the member publishes and no more characters than it
/// publishes ([`MAX_BASIC_AUTH_FIELD_CHARACTERS`]).
fn published_field(field: &str, extra: &str) -> bool {
    field.chars().count() <= MAX_BASIC_AUTH_FIELD_CHARACTERS
        && field
            .chars()
            .all(|held| held.is_ascii_alphanumeric() || extra.contains(held))
}

/// Which member of the request a certificate reference is, as the refusal names it.
fn certificate_member_path(position: usize) -> String {
    format!("certificates[{position}].location.secretsManager.secretArn")
}

/// Likewise for the credentials of one proxy.
fn basic_auth_member_path(position: usize) -> String {
    format!(
        "proxyConfiguration.proxies[{position}].externalProxy.credentials.basicAuth.secretArn"
    )
}

/// How a start refuses certificate material: the fixed text of the setup step that failed
/// ([`CERTIFICATE_SETUP_REFUSAL`]), then the clause for what the material is not, carrying the
/// request's own secret ARN and — where the fault IS a validity bound — the bound the stored
/// certificate holds. Nothing of the material itself, which is a secret's content.
///
/// A window fault quotes the bound the caller has to act on, because it is what says WHEN the
/// material becomes (or stopped being) usable: a closed window quotes its `notAfter` and asks
/// for a renewal, an unopened one quotes its `notBefore`. A fault that is not about the window
/// quotes no instant, since there is no certificate to read one off. Which request member
/// referenced the secret is the `fieldList` entry's business
/// ([`UnusableSecretMaterial::member`]), which is where a client reads it programmatically.
fn certificate_refusal(secret_arn: &str, fault: CertificateMaterialFault) -> String {
    let said = match fault {
        CertificateMaterialFault::NotACertificate => format!(
            "Certificate content is not valid PEM/X.509 format: {secret_arn}. Check your \
             certificate format in Secrets Manager."
        ),
        CertificateMaterialFault::NotYetValid(not_before) => format!(
            "Certificate is not yet valid. Valid from: {}. Certificate: {secret_arn}",
            certificate_instant(not_before)
        ),
        CertificateMaterialFault::Expired(not_after) => format!(
            "Certificate has expired on: {}. Renew your certificate and retry: {secret_arn}",
            certificate_instant(not_after)
        ),
    };
    format!("{CERTIFICATE_SETUP_REFUSAL}{said}")
}

/// A validity bound as a refusal quotes it: the instant to the second, `YYYY-MM-DDThh:mm:ssZ`.
///
/// Rendered through the one timestamp rendering this workspace has (`aws_smithy_types`' calendar
/// arithmetic) rather than computed here, off WHOLE seconds, so no fraction is ever printed —
/// an X.509 validity bound carries none anyway.
fn certificate_instant(at: SystemTime) -> String {
    let seconds = match at.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
        Err(before) => {
            i64::try_from(before.duration().as_secs()).map_or(i64::MIN, i64::wrapping_neg)
        }
    };
    ::aws_smithy_types::DateTime::from_secs(seconds)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_default()
}

/// How a start refuses proxy credentials, the same way: the fixed text of the setup step that
/// failed ([`PROXY_SETUP_REFUSAL`]), then the clause for the FIELD of the credentials the
/// caller has to correct.
///
/// The whole sentence is fixed text but the field's name: the secret is not named at all,
/// because what a caller has to act on is which field of the credentials it must add or
/// respell, and the secret it keeps them in is the `fieldList` entry's business
/// ([`UnusableSecretMaterial::member`]). Material that is no JSON object at all states neither
/// published field, so it is reported as the first one missing — the same sentence, rather than
/// a second one for a caller to match.
fn basic_auth_refusal(fault: BasicAuthMaterialFault) -> String {
    let said = match fault {
        BasicAuthMaterialFault::NotAJsonObject | BasicAuthMaterialFault::NoUsername => {
            missing_basic_auth_field("username")
        }
        BasicAuthMaterialFault::NoPassword => missing_basic_auth_field("password"),
        // Present, but spelled outside what the member publishes: "a JSON object with username
        // and password string fields that meet validation requirements" (source: smithy_query
        // query="shape" shape="BasicAuth").
        BasicAuthMaterialFault::UsernameRefused => refused_basic_auth_field("username"),
        BasicAuthMaterialFault::PasswordRefused => refused_basic_auth_field("password"),
    };
    format!("{PROXY_SETUP_REFUSAL}{said}")
}

/// The clause for a published `BasicAuth` field the credentials do not state as a non-empty
/// string.
fn missing_basic_auth_field(field: &str) -> String {
    format!("Field '{field}' is missing or empty in secret")
}

/// The clause for one the credentials state outside the characters or the length the member
/// publishes.
fn refused_basic_auth_field(field: &str) -> String {
    format!("Field '{field}' in secret does not meet validation requirements")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// One certificate authority, minted for the window `(not_before, not_after)` so the
    /// window a reading reports is one no code here holds as a literal.
    fn authority(common_name: &str, not_before: SystemTime, not_after: SystemTime) -> String {
        let mut parameters = ::rcgen::CertificateParams::new(Vec::<String>::new())
            .expect("the certificate parameters are well-formed");
        parameters.distinguished_name = ::rcgen::DistinguishedName::new();
        parameters
            .distinguished_name
            .push(::rcgen::DnType::CommonName, common_name);
        parameters.is_ca = ::rcgen::IsCa::Ca(::rcgen::BasicConstraints::Unconstrained);
        parameters.not_before = ::time::OffsetDateTime::from(not_before);
        parameters.not_after = ::time::OffsetDateTime::from(not_after);
        let key = ::rcgen::KeyPair::generate().expect("a key pair");
        parameters
            .self_signed(&key)
            .expect("a self-signed authority")
            .pem()
    }

    /// RULE: material holds a usable certificate exactly when it frames PEM X.509
    /// certificates and the clock lies inside the window of every one of them.
    #[test]
    fn certificate_material_is_usable_only_inside_every_window() {
        let now = SystemTime::now();
        let day = Duration::from_secs(86_400);
        let valid = authority("valid-ca", now - day, now + day);
        let expired = authority("expired-ca", now - day * 3, now - day);
        let not_yet = authority("future-ca", now + day, now + day * 3);

        let cases: Vec<(&str, String, Result<usize, CertificateMaterialFault>)> = vec![
            ("one certificate inside its window", valid.clone(), Ok(1)),
            (
                "two certificates, both inside their windows",
                format!("{valid}{valid}"),
                Ok(2),
            ),
            (
                "the certificate carried in a JSON field beside others",
                ::serde_json::json!({"note": "ca", "certificate": valid.clone()}).to_string(),
                Ok(1),
            ),
            (
                "a window that has closed",
                expired.clone(),
                Err(CertificateMaterialFault::Expired(
                    // Read back off the certificate itself, so the case states the window
                    // rather than restating this module.
                    window_of(&expired).1,
                )),
            ),
            (
                "a window that has not opened",
                not_yet.clone(),
                Err(CertificateMaterialFault::NotYetValid(
                    window_of(&not_yet).0,
                )),
            ),
            (
                "a usable certificate beside an expired one",
                format!("{valid}{expired}"),
                Err(CertificateMaterialFault::Expired(window_of(&expired).1)),
            ),
            (
                "material that is no PEM at all",
                "not-a-certificate".to_string(),
                Err(CertificateMaterialFault::NotACertificate),
            ),
            (
                "an empty value",
                String::new(),
                Err(CertificateMaterialFault::NotACertificate),
            ),
            (
                "a PEM message of another type",
                "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n".to_string(),
                Err(CertificateMaterialFault::NotACertificate),
            ),
            (
                "certificate framing whose body is not a certificate",
                format!("{CERTIFICATE_PEM_BEGIN}\nAAAA\n{CERTIFICATE_PEM_END}\n"),
                Err(CertificateMaterialFault::NotACertificate),
            ),
            (
                "a begin boundary with no end boundary",
                format!("{CERTIFICATE_PEM_BEGIN}\nAAAA\n"),
                Err(CertificateMaterialFault::NotACertificate),
            ),
        ];

        for (case, material, expected) in cases {
            let read = certificate_authorities_in(&material, now);
            match expected {
                Ok(count) => {
                    let authorities = read.unwrap_or_else(|fault| {
                        panic!("case {case:?}: expected {count} authorities, got {fault:?}")
                    });
                    assert_eq!(
                        authorities.len(),
                        count,
                        "case {case:?}: expected {count} authorities, got {authorities:?}"
                    );
                    for held in &authorities {
                        assert!(
                            held.starts_with(CERTIFICATE_PEM_BEGIN)
                                && held.ends_with(CERTIFICATE_PEM_END),
                            "case {case:?}: an installed authority is one PEM message, got \
                             {held:?}"
                        );
                    }
                }
                Err(fault) => assert_eq!(
                    read.as_ref().err(),
                    Some(&fault),
                    "case {case:?}: expected {fault:?}, got {read:?}"
                ),
            }
        }
    }

    /// The validity window `pem` carries, read by the parser rather than remembered.
    fn window_of(pem: &str) -> (SystemTime, SystemTime) {
        use ::x509_cert::der::DecodePem;

        let read = ::x509_cert::Certificate::from_pem(pem.as_bytes()).expect("a certificate");
        let validity = &read.tbs_certificate.validity;
        (
            validity.not_before.to_system_time(),
            validity.not_after.to_system_time(),
        )
    }

    /// RULE: proxy credentials are a JSON object with a `username` and a `password` string,
    /// each within the characters and the length the member publishes.
    #[test]
    fn proxy_credentials_need_both_published_fields() {
        let cases: Vec<(&str, String, Result<(), BasicAuthMaterialFault>)> = vec![
            (
                // The layout the member's own documentation shows.
                "both fields",
                ::serde_json::json!({"username": "proxy_user", "password": "secure_password"})
                    .to_string(),
                Ok(()),
            ),
            (
                "both fields, in the published characters",
                ::serde_json::json!({"username": "proxy.user@example", "password": "s3cure!pass"})
                    .to_string(),
                Ok(()),
            ),
            (
                "both fields beside another the service does not read",
                ::serde_json::json!({"username": "u", "password": "p", "note": "n"}).to_string(),
                Ok(()),
            ),
            (
                "every published character of each field",
                ::serde_json::json!({
                    "username": "aZ09@._+=-",
                    "password": "aZ09@._+=-!#$%&*",
                })
                .to_string(),
                Ok(()),
            ),
            (
                "both fields at the published length",
                ::serde_json::json!({
                    "username": "u".repeat(MAX_BASIC_AUTH_FIELD_CHARACTERS),
                    "password": "p".repeat(MAX_BASIC_AUTH_FIELD_CHARACTERS),
                })
                .to_string(),
                Ok(()),
            ),
            (
                "a username one character past the published length",
                ::serde_json::json!({
                    "username": "u".repeat(MAX_BASIC_AUTH_FIELD_CHARACTERS + 1),
                    "password": "p",
                })
                .to_string(),
                Err(BasicAuthMaterialFault::UsernameRefused),
            ),
            (
                "a password one character past the published length",
                ::serde_json::json!({
                    "username": "u",
                    "password": "p".repeat(MAX_BASIC_AUTH_FIELD_CHARACTERS + 1),
                })
                .to_string(),
                Err(BasicAuthMaterialFault::PasswordRefused),
            ),
            (
                "a username with no password",
                ::serde_json::json!({"username": "u"}).to_string(),
                Err(BasicAuthMaterialFault::NoPassword),
            ),
            (
                "an empty password",
                ::serde_json::json!({"username": "u", "password": ""}).to_string(),
                Err(BasicAuthMaterialFault::NoPassword),
            ),
            (
                "a password that is no string",
                ::serde_json::json!({"username": "u", "password": 1}).to_string(),
                Err(BasicAuthMaterialFault::NoPassword),
            ),
            (
                "a password with no username",
                ::serde_json::json!({"password": "p"}).to_string(),
                Err(BasicAuthMaterialFault::NoUsername),
            ),
            (
                "a value that is no JSON document",
                "proxy_user:secure_password".to_string(),
                Err(BasicAuthMaterialFault::NotAJsonObject),
            ),
            (
                "a JSON value that is no object",
                "[\"u\",\"p\"]".to_string(),
                Err(BasicAuthMaterialFault::NotAJsonObject),
            ),
            (
                "a password outside the published characters",
                ::serde_json::json!({"username": "u", "password": "p p"}).to_string(),
                Err(BasicAuthMaterialFault::PasswordRefused),
            ),
        ];

        for (case, material, expected) in cases {
            let read = basic_auth_in(&material);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// `at` as `YYYY-MM-DDThh:mm:ssZ`: rendered from the instant's OWN calendar components by
    /// the date-time library rather than by the module under test.
    fn rendered(at: SystemTime) -> String {
        let at = ::time::OffsetDateTime::from(at);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            at.year(),
            u8::from(at.month()),
            at.day(),
            at.hour(),
            at.minute(),
            at.second()
        )
    }

    /// RULE: a refusal is the fixed text of the SETUP STEP that failed, then the clause for what
    /// the material is not — naming the secret the request referenced where the step quotes it,
    /// and quoting the validity bound the stored certificate holds where the fault IS that bound
    /// — while the request member that referenced the secret is what the `fieldList` entry
    /// names; neither carries anything of the material itself, which is a secret's content.
    #[test]
    fn a_refusal_states_the_setup_step_that_failed() {
        let secret = "arn:aws:secretsmanager:us-east-1:000000000000:secret:ca-AbCdEf";
        let day = Duration::from_secs(86_400);
        // Whole seconds, which is the precision an X.509 validity bound carries. Two instants
        // either side of one another, so a quoted bound is this case's own and not the clock's.
        let closed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000);
        let unopened = closed + day * 3;

        // (case, the refusal, the whole sentence it must be, whether it names the secret)
        for (case, said, expected, names_secret) in [
            (
                "material that is no certificate",
                certificate_refusal(secret, CertificateMaterialFault::NotACertificate),
                format!(
                    "Failed to set up certificate. Validate your certificate config: \
                     Certificate content is not valid PEM/X.509 format: {secret}. Check your \
                     certificate format in Secrets Manager."
                ),
                true,
            ),
            (
                "a window that has closed",
                certificate_refusal(secret, CertificateMaterialFault::Expired(closed)),
                format!(
                    "Failed to set up certificate. Validate your certificate config: \
                     Certificate has expired on: {}. Renew your certificate and retry: {secret}",
                    rendered(closed)
                ),
                true,
            ),
            (
                "a window that has not opened",
                certificate_refusal(secret, CertificateMaterialFault::NotYetValid(unopened)),
                format!(
                    "Failed to set up certificate. Validate your certificate config: \
                     Certificate is not yet valid. Valid from: {}. Certificate: {secret}",
                    rendered(unopened)
                ),
                true,
            ),
            (
                "credentials that are no JSON object",
                basic_auth_refusal(BasicAuthMaterialFault::NotAJsonObject),
                "Failed to set up browser proxy: Field 'username' is missing or empty in secret"
                    .to_string(),
                false,
            ),
            (
                "credentials stating no password",
                basic_auth_refusal(BasicAuthMaterialFault::NoPassword),
                "Failed to set up browser proxy: Field 'password' is missing or empty in secret"
                    .to_string(),
                false,
            ),
            (
                "credentials stating no username",
                basic_auth_refusal(BasicAuthMaterialFault::NoUsername),
                "Failed to set up browser proxy: Field 'username' is missing or empty in secret"
                    .to_string(),
                false,
            ),
            (
                "a username outside what the member publishes",
                basic_auth_refusal(BasicAuthMaterialFault::UsernameRefused),
                "Failed to set up browser proxy: Field 'username' in secret does not meet \
                 validation requirements"
                    .to_string(),
                false,
            ),
            (
                "a password outside what the member publishes",
                basic_auth_refusal(BasicAuthMaterialFault::PasswordRefused),
                "Failed to set up browser proxy: Field 'password' in secret does not meet \
                 validation requirements"
                    .to_string(),
                false,
            ),
        ] {
            assert_eq!(
                said, expected,
                "case {case:?}: expected {expected:?}, got {said:?}"
            );
            assert_eq!(
                said.contains(secret),
                names_secret,
                "case {case:?}: expected naming the secret to be {names_secret}, got {said:?}"
            );
        }

        assert_eq!(
            certificate_member_path(3),
            "certificates[3].location.secretsManager.secretArn",
            "case \"a certificate reference\": the member a fieldList entry names"
        );
        assert_eq!(
            basic_auth_member_path(0),
            "proxyConfiguration.proxies[0].externalProxy.credentials.basicAuth.secretArn",
            "case \"a proxy credential reference\": the member a fieldList entry names"
        );
    }
}
