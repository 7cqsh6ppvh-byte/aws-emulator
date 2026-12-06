// SPDX-License-Identifier: CC0-1.0

//! The PAYMENT half of this plane's resource-credential flow: which credential provider a
//! `resourceCredentialProviderName` names, and the vendor-specific authentication token a
//! workload presents to that vendor's API.
//!
//! A payment credential provider belongs to this account's TOKEN VAULT, which the AgentCore
//! CONTROL plane owns — this plane creates none, and the only identifier a request carries for
//! one is the provider's name — so the name is resolved against the component that OWNS the
//! provider ([`payment_provider_configuration`]) rather than against any record of this plane,
//! the same idiom the API key and OAuth2 halves beside it use
//! ([`super::api_key_secret_of_provider`], [`super::oauth2_provider_of_name`]). A name that
//! plane holds no provider under is refused with this plane's one sentence for a
//! resource-credential miss ([`super::RESOURCE_CREDENTIAL_PROVIDER_NOT_FOUND_MESSAGE`]).
//!
//! # Which token a request is answered with
//!
//! The vendor of the provider the account HOLDS decides it, never the bytes of the request:
//! `PaymentTokenRequestInput` is a union with one member per vendor, so a request carrying the
//! member of another vendor than the provider's is refused
//! ([`payment_token_request_vendor_mismatch`]) rather than answered with a token no connector
//! of either vendor could use. Two vendors can be answered at all, because those are the two a
//! `PaymentProviderConfigurationInput` carries credentials for (`CoinbaseCDP` and
//! `StripePrivy`, from
//! `smithy_query(query="shape", shape="PaymentProviderConfigurationInput")` of the owning
//! plane's model).
//!
//! # Where a token comes from
//!
//! From the credentials the provider keeps and from the request the token authorizes — nothing
//! is recorded, because this operation is `@readonly` and the vendor's API is what a token is
//! presented to:
//!
//! * the credentials themselves are NOT in either plane's store. A provider carries the
//!   Secrets Manager secret each of its credentials lives in, so each value is read from the
//!   service that HOLDS it ([`super::api_key_held_for`], the one read this plane makes of a
//!   credential provider's secret), and a provider whose secret nothing holds yields no token
//!   and therefore no success;
//! * the two JWTs the Coinbase Developer Platform connector presents are SIGNED with the
//!   credential each is signed with there — the provider's API key secret, which is the
//!   base64-encoded Ed25519 private key the vault admits for it, and its wallet secret, the
//!   P-256 private key a wallet operation is signed with — so what this plane answers is a
//!   token computed from the credential the create really stored, not bytes shaped like one;
//! * the Privy credential is the HTTP Basic token the vendor's API is called with, which is
//!   "Base64-encoded Basic Auth token (appId:appSecret)"
//!   (`smithy_query(query="shape", shape="StripePrivyTokenResponseOutput")`), and its
//!   authorization signature is the "Base64-encoded ECDSA P-256 authorization signature" over
//!   the request, computed with the authorization private key the provider holds.
//!
//! A credential whose value is not the key its token has to be produced with cannot produce
//! one: the provider is there, so that is a server failure
//! ([`ResourcePaymentTokenProblem::CredentialUnusable`]) and never a token signed with
//! something that is not that key.

use std::time::{Duration, SystemTime};

use ::service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control_plane;
use control_plane::state::{StoredPaymentProviderConfiguration, StoredPaymentSecret};

use crate::ops::types::{
    CoinbaseCdpTokenRequestInput, CoinbaseCdpTokenResponseOutput, PaymentTokenRequestInput,
    PaymentTokenResponseOutput, StripePrivyTokenRequestInput, StripePrivyTokenResponseOutput,
    StripeTokenResponseOutput,
};

use super::{ApiKeySecretLocation, ResourceApiKeyProblem};

/// How long a payment token this plane issues stays valid.
///
/// A CHOSEN window, not a documented one: AWS publishes no lifetime for one, so it is long
/// enough for a workload to present the token it just obtained to the vendor's API and short
/// enough that a caller can observe one run out.
pub const PAYMENT_TOKEN_TTL: Duration = Duration::from_secs(120);

/// The host a Coinbase Developer Platform request is addressed to when the request names none:
/// "Defaults to \"api.cdp.coinbase.com\"" (`smithy_query(query="shape",
/// shape="CoinbaseCdpTokenRequestInput", member="requestHost")`).
const COINBASE_CDP_DEFAULT_HOST: &str = "api.cdp.coinbase.com";

/// The host a Privy request is addressed to when the request names none: "Defaults to
/// \"api.privy.io\"" (`smithy_query(query="shape", shape="StripePrivyTokenRequestInput",
/// member="requestHost")`).
const STRIPE_PRIVY_DEFAULT_HOST: &str = "api.privy.io";

/// The `PaymentTokenRequestInput` member each vendor's token request is carried in
/// (`smithy_query(query="shape", shape="PaymentTokenRequestInput")`), named as the wire spells
/// it so a refusal names what the caller has to send.
const COINBASE_CDP_TOKEN_REQUEST_MEMBER: &str = "coinbaseCdpTokenRequest";
const STRIPE_PRIVY_TOKEN_REQUEST_MEMBER: &str = "stripePrivyTokenRequest";
const STRIPE_TOKEN_REQUEST_MEMBER: &str = "stripeTokenRequest";
const PAYPAL_TOKEN_REQUEST_MEMBER: &str = "payPalTokenRequest";

/// The request member a refusal of the token request names.
const PAYMENT_TOKEN_REQUEST_MEMBER: &str = "paymentTokenRequest";

/// The issuer a Coinbase Developer Platform bearer token names: the platform itself, which is
/// the one party a CDP API key is issued by and verified against.
const COINBASE_CDP_TOKEN_ISSUER: &str = "cdp";

/// The `alg` of the two signature schemes a payment token is signed under (RFC 7518 §3.1):
/// EdDSA over Ed25519 (RFC 8037 §3.1) for the API key the platform issues as an Ed25519 key,
/// and ECDSA over P-256 with SHA-256 for the wallet key.
const EDDSA_ALGORITHM: &str = "EdDSA";
const ES256_ALGORITHM: &str = "ES256";

/// The prefix the vendor issues a Privy authorization private key with, which the member's own
/// pattern admits in front of the key material — `^(wallet-auth:)?[a-zA-Z0-9+/=\-_\s]*$`
/// (`smithy_query(query="shape", shape="StripePrivyConfigurationInput",
/// member="authorizationPrivateKey")` of the owning plane's model).
const PRIVY_AUTHORIZATION_KEY_PREFIX: &str = "wallet-auth:";

/// The header a Privy request carries its app in, which is therefore part of the request its
/// authorization signature is computed over: "The Privy app ID for the privy-app-id header"
/// (`smithy_query(query="shape", shape="StripePrivyTokenResponseOutput", member="appId")`).
const PRIVY_APP_ID_HEADER: &str = "privy-app-id";

/// The version of the signed-request structure a Privy authorization signature is computed
/// over, and the method such a request is made with: `StripePrivyTokenRequestInput` carries a
/// body and no method, so the request its signature authorizes is a POST of that body.
const PRIVY_SIGNED_REQUEST_VERSION: i64 = 1;
const PRIVY_SIGNED_REQUEST_METHOD: &str = "POST";

/// RFC 8032 §5.1.5: an Ed25519 private key is a 32-octet seed, and §5.1.5 derives the 32-octet
/// public key from it — the two together being the 64-octet form a vendor issues such a key
/// pair in.
const ED25519_SEED_BYTES: usize = 32;
const ED25519_PUBLIC_KEY_BYTES: usize = 32;

/// Why the payment token a request asked for cannot be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourcePaymentTokenProblem {
    /// The account holds no payment credential provider of that name, so there are no
    /// credentials a token could be produced from. The modelled `ResourceNotFoundException`.
    NoSuchProvider,
    /// The store of the plane that owns credential providers could not be reached, which is
    /// this emulator's fault and not the request's.
    OwnerStoreUnavailable,
    /// The token request carries another vendor's member than the provider the account holds,
    /// so neither vendor's connector could use what either half describes. Carries the
    /// sentence the refusal is worded with.
    VendorMismatch(String),
    /// The provider exists, but one of the secrets its credentials live in could not be read.
    /// Carries the member at fault and what came back, for the trace.
    CredentialUnreadable { member: String, detail: String },
    /// The provider exists and its credential was read, but the value is not the key the
    /// token it signs has to be produced with. Carries the member at fault and the form
    /// expected of it.
    CredentialUnusable {
        member: String,
        expectation: String,
    },
}

/// The resource a call addressing the payment credential provider `name` acts on: the provider
/// as the plane that owns the token vault addresses it, in this account's default vault.
///
/// Built from the REQUEST alone — the name it carried and the region it was signed for — so the
/// authorization decision taken on it discloses nothing about whether that provider exists.
#[must_use]
pub fn payment_credential_provider_resource(region: &str, name: &str) -> String {
    control_plane::state::payment_credential_provider_arn(
        region,
        control_plane::state::DEFAULT_TOKEN_VAULT_ID,
        name,
    )
}

/// The vendor configuration the payment credential provider `name` keeps, from the store of the
/// plane that owns the account's token vault.
///
/// A READ of that plane's store: it answers exactly what `GetPaymentCredentialProvider` would
/// answer at this instant, with no transition left to materialise, so a provider that plane has
/// deleted stops resolving here at the same moment.
pub fn payment_provider_configuration<Eng: Send + Sync + 'static>(
    engine: &Eng,
    name: &str,
) -> Result<StoredPaymentProviderConfiguration, ResourcePaymentTokenProblem> {
    let Some(control) = control_plane::state::service_state(engine) else {
        return Err(ResourcePaymentTokenProblem::OwnerStoreUnavailable);
    };
    let store = control.lock();
    store
        .payment_credential_providers
        .get(name)
        .map(|held| held.configuration.clone())
        .ok_or(ResourcePaymentTokenProblem::NoSuchProvider)
}

/// How this plane words the refusal of a token request carrying another vendor's member than
/// the provider it named: the member such a provider's token is asked for in, and the vendor
/// whose credentials the account holds under that name.
///
/// The same sentence the owning plane refuses a create whose configuration and vendor disagree
/// with, said of the member this operation carries: the vendor decides which member of the
/// union the request carries, so the two are one request and not two independent members.
#[must_use]
pub fn payment_token_request_vendor_mismatch(vendor: &str, required_member: &str) -> String {
    format!(
        "{PAYMENT_TOKEN_REQUEST_MEMBER} must carry {required_member} for a \
         credentialProviderVendor of {vendor}"
    )
}

/// The vendor-specific token for `request`, produced from the credentials `configuration`
/// keeps.
///
/// Call it with NO state guard held — it reads the secrets the credentials live in, so it
/// awaits.
pub async fn payment_token_for(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    configuration: &StoredPaymentProviderConfiguration,
    request: &PaymentTokenRequestInput,
    now: SystemTime,
) -> Result<PaymentTokenResponseOutput, ResourcePaymentTokenProblem> {
    match (request, configuration) {
        (
            PaymentTokenRequestInput::coinbaseCdpTokenRequest(asked),
            StoredPaymentProviderConfiguration::CoinbaseCdp {
                api_key_id,
                api_key_secret,
                wallet_secret,
            },
        ) => {
            coinbase_cdp_token(
                ctx,
                region,
                api_key_id,
                api_key_secret,
                wallet_secret,
                asked,
                now,
            )
            .await
        }
        (
            PaymentTokenRequestInput::stripePrivyTokenRequest(asked),
            StoredPaymentProviderConfiguration::StripePrivy {
                app_id,
                app_secret,
                authorization_private_key,
                ..
            },
        ) => {
            stripe_privy_token(
                ctx,
                region,
                app_id,
                app_secret,
                authorization_private_key,
                asked,
                now,
            )
            .await
        }
        (
            PaymentTokenRequestInput::stripeTokenRequest(_),
            StoredPaymentProviderConfiguration::Stripe {
                publishable_key,
                restricted_key,
            },
        ) => {
            // The restricted key IS the bearer credential a Stripe REST call carries:
            // "a restricted key the merchant creates in the Stripe Dashboard", read out of
            // the secret the owning plane keeps it in. The publishable key is public by
            // Stripe's design and is reported as it was stored.
            let restricted_key_value = credential_value(
                ctx,
                region,
                restricted_key,
                control_plane::state::PAYMENT_RESTRICTED_KEY_MEMBER,
            )
            .await?;
            Ok(PaymentTokenResponseOutput::stripeTokenResponse(
                StripeTokenResponseOutput {
                    bearer_token: restricted_key_value,
                    publishable_key: publishable_key.clone(),
                },
            ))
        }
        (_other_vendor, held) => Err(ResourcePaymentTokenProblem::VendorMismatch(
            match required_member(held) {
                // The request carries another vendor's member than the provider the
                // account holds under that name.
                Some(member) if member != requested_member(request) => {
                    payment_token_request_vendor_mismatch(held.vendor(), member)
                }
                // The request and the provider name the same vendor, and no token of it
                // is produced from the credentials the owning plane keeps: PayPal's
                // bearer token is an access token PayPal's own authorization server
                // issues, and this model declares no token request for Amazon Pay at all.
                _ => payment_token_vendor_not_minted(held.vendor()),
            },
        )),
    }
}

/// The `PaymentTokenRequestInput` member a token of the provider `held` is asked for in,
/// and `None` for a vendor this model declares no token request for.
fn required_member(held: &StoredPaymentProviderConfiguration) -> Option<&'static str> {
    match held {
        StoredPaymentProviderConfiguration::CoinbaseCdp { .. } => {
            Some(COINBASE_CDP_TOKEN_REQUEST_MEMBER)
        }
        StoredPaymentProviderConfiguration::StripePrivy { .. } => {
            Some(STRIPE_PRIVY_TOKEN_REQUEST_MEMBER)
        }
        StoredPaymentProviderConfiguration::Stripe { .. } => Some(STRIPE_TOKEN_REQUEST_MEMBER),
        StoredPaymentProviderConfiguration::PayPal { .. } => Some(PAYPAL_TOKEN_REQUEST_MEMBER),
        StoredPaymentProviderConfiguration::AmazonPay { .. } => None,
    }
}

/// How this plane words the refusal of a token of a vendor whose credentials the account
/// holds and whose token nothing here produces.
#[must_use]
pub fn payment_token_vendor_not_minted(vendor: &str) -> String {
    format!(
        "{PAYMENT_TOKEN_REQUEST_MEMBER} names a credentialProviderVendor of {vendor}, whose \
         payment token is not produced from the credentials this account holds"
    )
}

/// The member a token request carries, named as the wire spells it.
///
/// Every member of the union is named, including the two vendors the owning plane holds no
/// credentials for at all (`Stripe` and PayPal, for which `PaymentProviderConfigurationInput`
/// declares no configuration): a request carrying one of those names a member no provider of
/// this account can be addressed by, which is what [`payment_token_for`] refuses.
#[must_use]
pub fn requested_member(request: &PaymentTokenRequestInput) -> &'static str {
    match request {
        PaymentTokenRequestInput::coinbaseCdpTokenRequest(_) => COINBASE_CDP_TOKEN_REQUEST_MEMBER,
        PaymentTokenRequestInput::stripePrivyTokenRequest(_) => STRIPE_PRIVY_TOKEN_REQUEST_MEMBER,
        PaymentTokenRequestInput::stripeTokenRequest(_) => STRIPE_TOKEN_REQUEST_MEMBER,
        PaymentTokenRequestInput::payPalTokenRequest(_) => PAYPAL_TOKEN_REQUEST_MEMBER,
    }
}

/// The two tokens a Coinbase Developer Platform request is presented with: the bearer token
/// every call carries, and the wallet authentication token a wallet write also carries.
async fn coinbase_cdp_token(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    api_key_id: &str,
    api_key_secret: &StoredPaymentSecret,
    wallet_secret: &StoredPaymentSecret,
    asked: &CoinbaseCdpTokenRequestInput,
    now: SystemTime,
) -> Result<PaymentTokenResponseOutput, ResourcePaymentTokenProblem> {
    let host = asked
        .request_host
        .as_deref()
        .unwrap_or(COINBASE_CDP_DEFAULT_HOST);
    // The one request the token authorizes, as the platform names it in a token's `uris` claim:
    // the method, the host and the path the call is made to.
    let uri = format!("{} {host}{}", asked.request_method, asked.request_path);
    let issued = super::unix_seconds(now);
    let expires = super::unix_seconds(now + PAYMENT_TOKEN_TTL);

    let api_key_material = credential_material(
        ctx,
        region,
        api_key_secret,
        control_plane::state::PAYMENT_API_KEY_SECRET_MEMBER,
    )
    .await?;
    let bearer_token = signed_compact_jws(
        &::serde_json::json!({
            "alg": EDDSA_ALGORITHM,
            "typ": ::service_common::jws_signing::TOKEN_HEADER_TYPE,
            "kid": api_key_id,
        }),
        &::serde_json::json!({
            "iss": COINBASE_CDP_TOKEN_ISSUER,
            "sub": api_key_id,
            "iat": issued,
            "nbf": issued,
            "exp": expires,
            "uris": [&uri],
        }),
        |signing_input| ed25519_signature(&api_key_material, signing_input),
    )
    .ok_or_else(|| {
        unusable_credential(
            control_plane::state::PAYMENT_API_KEY_SECRET_MEMBER,
            "a base64-encoded Ed25519 private key",
        )
    })?;

    // "Set to true for wallet write operations (requires walletSecret configured)", so the
    // wallet token is produced only for a request asking for one.
    let wallet_auth_token = if asked.include_wallet_auth_token {
        let wallet_material = credential_material(
            ctx,
            region,
            wallet_secret,
            control_plane::state::PAYMENT_WALLET_SECRET_MEMBER,
        )
        .await?;
        let mut claims = ::serde_json::json!({
            "iat": issued,
            "exp": expires,
            "uris": [&uri],
        });
        // "Request body JSON — used to generate wallet auth JWT": what the wallet token
        // authorizes is that body, carried as its digest rather than as the body itself.
        if let (Some(body), Some(members)) = (asked.request_body.as_deref(), claims.as_object_mut())
        {
            members.insert(
                "reqHash".to_string(),
                ::serde_json::json!(request_body_digest(body)),
            );
        }
        Some(
            signed_compact_jws(
                &::serde_json::json!({
                    "alg": ES256_ALGORITHM,
                    "typ": ::service_common::jws_signing::TOKEN_HEADER_TYPE,
                }),
                &claims,
                |signing_input| {
                    ecdsa_p256_signature(
                        &wallet_material,
                        signing_input,
                        &::aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
                    )
                },
            )
            .ok_or_else(|| {
                unusable_credential(
                    control_plane::state::PAYMENT_WALLET_SECRET_MEMBER,
                    "a base64-encoded PKCS#8 P-256 private key",
                )
            })?,
        )
    } else {
        None
    };

    Ok(PaymentTokenResponseOutput::coinbaseCdpTokenResponse(
        CoinbaseCdpTokenResponseOutput {
            bearer_token,
            wallet_auth_token,
        },
    ))
}

/// What a Privy request is authenticated with: the Basic token every call carries, and the
/// authorization signature a call changing a wallet also carries.
async fn stripe_privy_token(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    app_id: &str,
    app_secret: &StoredPaymentSecret,
    authorization_private_key: &StoredPaymentSecret,
    asked: &StripePrivyTokenRequestInput,
    now: SystemTime,
) -> Result<PaymentTokenResponseOutput, ResourcePaymentTokenProblem> {
    let app_secret_value = credential_value(
        ctx,
        region,
        app_secret,
        control_plane::state::PAYMENT_APP_SECRET_MEMBER,
    )
    .await?;
    // "Base64-encoded Basic Auth token (appId:appSecret) for the Authorization header" — the
    // HTTP Basic credential of RFC 7617 §2, over the app the provider is and the secret it
    // keeps.
    let basic_auth_token =
        ::aws_smithy_types::base64::encode(format!("{app_id}:{app_secret_value}").as_bytes());

    // "Set to true to generate privy-authorization-signature", so the signature is computed
    // only for a request asking for one.
    let authorization_signature = if asked.include_authorization_signature {
        let key_material = credential_material(
            ctx,
            region,
            authorization_private_key,
            control_plane::state::PAYMENT_AUTHORIZATION_PRIVATE_KEY_MEMBER,
        )
        .await?;
        let signed = privy_signed_request(app_id, asked).to_string();
        let signature = ecdsa_p256_signature(
            &key_material,
            signed.as_bytes(),
            &::aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        )
        .ok_or_else(|| {
            unusable_credential(
                control_plane::state::PAYMENT_AUTHORIZATION_PRIVATE_KEY_MEMBER,
                "a base64-encoded PKCS#8 P-256 private key",
            )
        })?;
        Some(::aws_smithy_types::base64::encode(&signature))
    } else {
        None
    };

    Ok(PaymentTokenResponseOutput::stripePrivyTokenResponse(
        StripePrivyTokenResponseOutput {
            // "Unix timestamp in milliseconds when the authorization signature expires", so an
            // expiry is reported for the signature that has one and for nothing else.
            request_expiry: authorization_signature
                .as_ref()
                .map(|_signature| unix_milliseconds(now + PAYMENT_TOKEN_TTL)),
            authorization_signature,
            app_id: app_id.to_string(),
            basic_auth_token,
        },
    ))
}

/// The request a Privy authorization signature is computed over: the version of the structure,
/// the method and URL the call is made to, the body it carries and the app header it is made
/// for.
///
/// The members are in the one order `::serde_json`'s object renders them in — sorted by name,
/// which is the canonical form a signed JSON structure is serialized in — so the bytes signed
/// here do not depend on how this file is written.
fn privy_signed_request(
    app_id: &str,
    asked: &StripePrivyTokenRequestInput,
) -> ::serde_json::Value {
    let host = asked
        .request_host
        .as_deref()
        .unwrap_or(STRIPE_PRIVY_DEFAULT_HOST);
    // A body that IS a JSON document is signed as that document, which is how the vendor's own
    // connector carries it; a body that is not one is signed as the text it is.
    let body = ::serde_json::from_str::<::serde_json::Value>(&asked.request_body)
        .unwrap_or_else(|_not_json| ::serde_json::json!(asked.request_body));
    ::serde_json::json!({
        "version": PRIVY_SIGNED_REQUEST_VERSION,
        "method": PRIVY_SIGNED_REQUEST_METHOD,
        "url": format!("https://{host}{}", asked.request_path),
        "body": body,
        "headers": { PRIVY_APP_ID_HEADER: app_id },
    })
}

/// The digest of a request body a wallet token authorizes, lowercase hex as a digest is
/// rendered.
fn request_body_digest(body: &str) -> String {
    let digest = ::aws_lc_rs::digest::digest(&::aws_lc_rs::digest::SHA256, body.as_bytes());
    ::hex::encode(digest.as_ref())
}

/// `claims` as a compact JWS (RFC 7515 §3.1) signed by `sign`:
/// `base64url(header) '.' base64url(claims) '.' base64url(signature)`, the signature computed
/// over the ENCODED header and payload joined by `.` (RFC 7515 §5.1).
///
/// `None` when the credential could not sign, in which case the caller answers no token rather
/// than one whose third segment is not a signature.
fn signed_compact_jws(
    header: &::serde_json::Value,
    claims: &::serde_json::Value,
    sign: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Option<String> {
    let signing_input = format!(
        "{}.{}",
        ::service_common::jwt::encode_base64url(header.to_string().as_bytes()),
        ::service_common::jwt::encode_base64url(claims.to_string().as_bytes())
    );
    let signature = sign(signing_input.as_bytes())?;
    Some(format!(
        "{signing_input}.{}",
        ::service_common::jwt::encode_base64url(&signature)
    ))
}

/// The signature over `message` by the Ed25519 private key `material` holds, as RFC 8032
/// §5.1.6 computes it.
///
/// The key material is the 64-octet form a vendor issues such a key in — the seed followed by
/// the public key it derives, which is checked against the seed — and the 32-octet seed alone
/// is accepted as the private key RFC 8032 §5.1.5 defines. `None` for anything else: that is
/// not an Ed25519 private key, so it signs nothing.
fn ed25519_signature(material: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    use ::aws_lc_rs::signature::Ed25519KeyPair;

    let pair = match material.len() {
        ED25519_SEED_BYTES => Ed25519KeyPair::from_seed_unchecked(material).ok()?,
        length if length == ED25519_SEED_BYTES + ED25519_PUBLIC_KEY_BYTES => {
            let (seed, public_key) = material.split_at(ED25519_SEED_BYTES);
            Ed25519KeyPair::from_seed_and_public_key(seed, public_key).ok()?
        }
        _other_length => return None,
    };
    Some(pair.sign(message).as_ref().to_vec())
}

/// The ECDSA signature over `message` by the P-256 private key `material` holds, in the
/// encoding `algorithm` names — the fixed `R || S` of RFC 7518 §3.4 for a JWS, and the ASN.1
/// DER structure of RFC 3279 §2.2.3 for a signature that travels on its own.
///
/// The key material is the PKCS#8 `PrivateKeyInfo` (RFC 5958 §2) a vendor issues such a key in.
/// `None` for anything else: that is not a P-256 private key, so it signs nothing.
fn ecdsa_p256_signature(
    material: &[u8],
    message: &[u8],
    algorithm: &'static ::aws_lc_rs::signature::EcdsaSigningAlgorithm,
) -> Option<Vec<u8>> {
    let pair = ::aws_lc_rs::signature::EcdsaKeyPair::from_pkcs8(algorithm, material).ok()?;
    let signature = pair
        .sign(&::aws_lc_rs::rand::SystemRandom::new(), message)
        .ok()?;
    Some(signature.as_ref().to_vec())
}

/// The key material one of a provider's credentials carries: the bytes its base64 value
/// encodes.
///
/// The value a vendor issues a key as is base64 over either alphabet, padded or not, and the
/// Privy authorization key carries the vendor's own prefix in front of it
/// ([`PRIVY_AUTHORIZATION_KEY_PREFIX`]); whitespace is not part of the encoding. The decoding
/// itself is the tree's one base64 decoder.
///
/// Call it with NO state guard held — it reads the secret the credential lives in, so it
/// awaits.
async fn credential_material(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    secret: &StoredPaymentSecret,
    member: &str,
) -> Result<Vec<u8>, ResourcePaymentTokenProblem> {
    let value = credential_value(ctx, region, secret, member).await?;
    let compact: String = value
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let encoded = compact
        .strip_prefix(PRIVY_AUTHORIZATION_KEY_PREFIX)
        .unwrap_or(compact.as_str());
    ::service_common::jwt::decode_base64url(encoded).ok_or_else(|| {
        unusable_credential(member, "a base64-encoded key the vendor issues for it")
    })
}

/// The value one of a provider's credentials holds, read out of the service that holds the
/// secret it lives in.
///
/// The read is the one this plane makes of every credential a provider keeps
/// ([`super::api_key_held_for`]): a secret's value is a JSON document, and the value sits in it
/// under the JSON key the provider reports for that secret — the caller's own key for a secret
/// they manage, and the member the value was sent as for the secret the SERVICE manages, whose
/// document layout the caller never named.
///
/// Call it with NO state guard held — it awaits.
async fn credential_value(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    secret: &StoredPaymentSecret,
    member: &str,
) -> Result<String, ResourcePaymentTokenProblem> {
    let location = ApiKeySecretLocation {
        secret_arn: secret.secret_arn.clone(),
        json_key: Some(
            secret
                .json_key
                .clone()
                .unwrap_or_else(|| member.to_string()),
        ),
    };
    super::api_key_held_for(ctx, region, &location)
        .await
        .map_err(|problem| match problem {
            ResourceApiKeyProblem::SecretUnreadable(detail) => {
                ResourcePaymentTokenProblem::CredentialUnreadable {
                    member: member.to_string(),
                    detail,
                }
            }
            ResourceApiKeyProblem::NoSuchProvider
            | ResourceApiKeyProblem::OwnerStoreUnavailable => {
                ResourcePaymentTokenProblem::OwnerStoreUnavailable
            }
        })
}

/// The problem of a credential whose value is not the key it has to be: the member at fault and
/// the form expected of it.
fn unusable_credential(member: &str, expectation: &str) -> ResourcePaymentTokenProblem {
    ResourcePaymentTokenProblem::CredentialUnusable {
        member: member.to_string(),
        expectation: expectation.to_string(),
    }
}

/// `time` as whole milliseconds since the epoch, which is the unit the Privy signature's own
/// expiry is reported in.
fn unix_milliseconds(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|since_epoch| i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The instant every case is decided at.
    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    /// RULE: the request a Privy authorization signature is computed over carries the version,
    /// the method, the URL the call is addressed to, the body and the app header — with the
    /// host the request named, else the one the vendor's API is published at.
    #[test]
    fn the_signed_privy_request_is_the_call_the_signature_authorizes() {
        for (case, host, path, body, expected_url, expected_body) in [
            (
                "the vendor's own host",
                None,
                "/v1/wallets",
                r#"{"amount":"1.00"}"#,
                "https://api.privy.io/v1/wallets",
                ::serde_json::json!({"amount":"1.00"}),
            ),
            (
                "a host the request named",
                Some("api.privy.example"),
                "/v1/wallets/w-1/rpc",
                r#"{"method":"eth_signTransaction"}"#,
                "https://api.privy.example/v1/wallets/w-1/rpc",
                ::serde_json::json!({"method":"eth_signTransaction"}),
            ),
            (
                "a body that is no JSON document",
                None,
                "/v1/transactions",
                "not-a-document",
                "https://api.privy.io/v1/transactions",
                ::serde_json::json!("not-a-document"),
            ),
        ] {
            let asked = StripePrivyTokenRequestInput {
                request_host: host.map(str::to_string),
                request_path: path.to_string(),
                request_body: body.to_string(),
                include_authorization_signature: true,
            };
            let signed = privy_signed_request("app-1", &asked);
            assert_eq!(
                signed["url"],
                ::serde_json::json!(expected_url),
                "case {case:?}: expected {expected_url:?}, got {signed}"
            );
            assert_eq!(
                signed["body"], expected_body,
                "case {case:?}: expected the body the call carries, got {signed}"
            );
            assert_eq!(
                signed["method"],
                ::serde_json::json!(PRIVY_SIGNED_REQUEST_METHOD),
                "case {case:?}: expected the method such a request is made with, got {signed}"
            );
            assert_eq!(
                signed["headers"][PRIVY_APP_ID_HEADER],
                ::serde_json::json!("app-1"),
                "case {case:?}: expected the app the request is made for, got {signed}"
            );
            assert_eq!(
                signed["version"],
                ::serde_json::json!(PRIVY_SIGNED_REQUEST_VERSION),
                "case {case:?}: expected the structure's version, got {signed}"
            );
        }
    }

    /// RULE: a credential signs only when its value IS the key its scheme needs; anything else
    /// signs nothing at all.
    #[test]
    fn only_a_key_of_the_schemes_own_kind_signs() {
        let seed = [7_u8; ED25519_SEED_BYTES];
        let public = ::service_common::ssh_ed25519::public_key_bytes(&seed)
            .expect("the public half of the seed");
        let keypair: Vec<u8> = seed.iter().chain(public.iter()).copied().collect();

        for (case, material, signs) in [
            ("the seed alone", seed.to_vec(), true),
            ("the seed and the public key it derives", keypair, true),
            (
                "the seed and another key's public half",
                seed.iter().chain([0_u8; 32].iter()).copied().collect(),
                false,
            ),
            ("a value of no key length at all", vec![1, 2, 3], false),
        ] {
            let signed = ed25519_signature(&material, b"signing input");
            assert_eq!(
                signed.is_some(),
                signs,
                "case {case:?}: expected a signature {signs:?}, got {:?}",
                signed.map(|signature| signature.len())
            );
        }

        for (case, material) in [
            ("a value that is no DER structure", vec![9_u8; 64]),
            ("no material at all", Vec::new()),
        ] {
            let signed = ecdsa_p256_signature(
                &material,
                b"signing input",
                &::aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            );
            assert!(
                signed.is_none(),
                "case {case:?}: expected no signature, got {signed:?}"
            );
        }
    }

    /// RULE: the three segments of a token this plane signs are the encoded header, the encoded
    /// claims and the signature over the two — and a credential that cannot sign yields no
    /// token.
    #[test]
    fn a_signed_token_carries_the_signature_over_its_own_segments() {
        let seed = [3_u8; ED25519_SEED_BYTES];
        let header = ::serde_json::json!({ "alg": EDDSA_ALGORITHM, "typ": "JWT" });
        let claims = ::serde_json::json!({ "iss": COINBASE_CDP_TOKEN_ISSUER, "sub": "key-1" });
        let token = signed_compact_jws(&header, &claims, |input| {
            ed25519_signature(&seed, input)
        })
        .expect("a signed token");
        let segments: Vec<&str> = token.split('.').collect();
        assert_eq!(
            segments.len(),
            3,
            "case \"a compact JWS\": expected three segments, got {token:?}"
        );
        let read = ::service_common::jwt::decode_base64url(segments[1])
            .expect("the claims segment decodes");
        assert_eq!(
            ::serde_json::from_slice::<::serde_json::Value>(&read).expect("a JSON claim set"),
            claims,
            "case \"a compact JWS\": expected the claims as signed, got {token:?}"
        );
        let signature = ::service_common::jwt::decode_base64url(segments[2])
            .expect("the signature segment decodes");
        let signing_input = format!("{}.{}", segments[0], segments[1]);
        assert!(
            ::aws_lc_rs::signature::UnparsedPublicKey::new(
                &::aws_lc_rs::signature::ED25519,
                ::service_common::ssh_ed25519::public_key_bytes(&seed).expect("the public half"),
            )
            .verify(signing_input.as_bytes(), &signature)
            .is_ok(),
            "case \"a compact JWS\": expected a signature its own key verifies, got {token:?}"
        );
        assert!(
            signed_compact_jws(&header, &claims, |_input| None).is_none(),
            "case \"a credential that cannot sign\": expected no token at all"
        );
    }

    /// RULE: the expiry reported for a Privy signature is the instant the token stops being
    /// valid, in milliseconds.
    #[test]
    fn the_reported_expiry_is_the_window_in_milliseconds() {
        let expires = unix_milliseconds(now() + PAYMENT_TOKEN_TTL);
        assert_eq!(
            expires,
            (super::super::unix_seconds(now()) + i64::try_from(PAYMENT_TOKEN_TTL.as_secs()).unwrap_or_default()) * 1_000,
            "case \"the issued window\": expected the window's end in milliseconds, got \
             {expires}"
        );
    }

    /// RULE: the member a refusal names is the one a token of the held provider's vendor is
    /// asked for in, and every member of the union is named as the wire spells it.
    #[test]
    fn a_mismatch_names_the_member_the_held_vendor_requires() {
        let sentence = payment_token_request_vendor_mismatch(
            control_plane::state::PAYMENT_VENDOR_COINBASE_CDP,
            COINBASE_CDP_TOKEN_REQUEST_MEMBER,
        );
        assert_eq!(
            sentence,
            "paymentTokenRequest must carry coinbaseCdpTokenRequest for a \
             credentialProviderVendor of CoinbaseCDP",
            "case \"a Coinbase provider asked for another vendor's token\": got {sentence:?}"
        );
        for (case, request, expected) in [
            (
                "the Coinbase member",
                PaymentTokenRequestInput::coinbaseCdpTokenRequest(
                    CoinbaseCdpTokenRequestInput::default(),
                ),
                "coinbaseCdpTokenRequest",
            ),
            (
                "the Privy member",
                PaymentTokenRequestInput::stripePrivyTokenRequest(
                    StripePrivyTokenRequestInput::default(),
                ),
                "stripePrivyTokenRequest",
            ),
            (
                "the Stripe member",
                PaymentTokenRequestInput::stripeTokenRequest(
                    crate::ops::types::StripeTokenRequestInput::default(),
                ),
                "stripeTokenRequest",
            ),
            (
                "the PayPal member",
                PaymentTokenRequestInput::payPalTokenRequest(
                    crate::ops::types::PayPalTokenRequestInput::default(),
                ),
                "payPalTokenRequest",
            ),
        ] {
            let named = requested_member(&request);
            assert_eq!(
                named, expected,
                "case {case:?}: expected {expected:?}, got {named:?}"
            );
        }
    }
}
