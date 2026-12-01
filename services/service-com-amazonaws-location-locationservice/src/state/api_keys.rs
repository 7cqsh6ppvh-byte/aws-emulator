// SPDX-License-Identifier: CC0-1.0

//! The API KEY resources of this account: what one holds, how its opaque key value is
//! minted, and how a read reports it.
//!
//! Kept beside [`super`] rather than inside one operation's file because the three key
//! operations (`CreateKey`, `DescribeKey`, `DeleteKey`) all reach the same per-account map,
//! and a key's reported form has to be the same whichever of them answers it.

use std::collections::BTreeMap;

use super::EpochMillis;

/// One API key resource: the members a key read reports for it, with the restrictions kept
/// as the modelled `ApiKeyRestrictions` the key was created with so a read reports what the
/// create stored.
#[derive(Debug, Clone)]
pub struct ApiKey {
    pub name: String,
    pub arn: String,
    /// "The key value/string of an API key. This value is used when making API calls to
    /// authorize the call" (`CreateKeyResponse$Key`) — minted by
    /// [`mint_api_key_value`], never computed from the request.
    pub key: String,
    /// `DescribeKey` models `Description` as optional, so a key created without one reports
    /// no description rather than an empty string.
    pub description: Option<String>,
    pub restrictions: crate::ops::types::ApiKeyRestrictions,
    /// The instant the key stops authorizing calls, or `None` for a key that never does —
    /// one whose create asked for no expiry (`CreateKeyRequest$NoExpiry`) or named none at
    /// all.
    pub expire_time: Option<EpochMillis>,
    pub tags: BTreeMap<String, String>,
    pub create_time: EpochMillis,
    pub update_time: EpochMillis,
}

/// `arn:aws:geo:<region>:<account>:key/<name>` — the format `CreateKeyResponse$KeyArn`
/// documents: "Format example: arn:aws:geo:region:account-id:key/ExampleKey"
/// (`smithy_query(query="doc",shape="CreateKeyResponse",member="KeyArn")`), whose resource
/// field is that path and the key's own name.
pub fn api_key_arn(region: &str, name: &str) -> String {
    ::engine::emulator_arn("geo", region, &format!("{API_KEY_ARN_PATH}/{name}"))
}

/// The resource path an API key's ARN carries, as the member doc above spells it.
pub const API_KEY_ARN_PATH: &str = "key";

/// How this service names an API key resource in a refusal about it, as the `*_RESOURCE`
/// constants of [`super`] name the other resources of this API.
pub const API_KEY_RESOURCE: &str = "API key";

/// Emulator memory bound, NOT an AWS quota: API key resources held at once. `CreateKey`
/// refuses past it with the modelled `ServiceQuotaExceededException` rather than growing
/// the store without limit, exactly as every other resource plane of this service does.
pub const MAX_API_KEYS: usize = 1_000;

/// How many characters a minted key value carries.
///
/// The modelled `ApiKey` shape bounds the value at 1000 characters and states no form for
/// it, so the length is this emulator's: long enough that the value is not guessable, and
/// well inside that bound.
const API_KEY_VALUE_CHARACTERS: usize = 64;

/// A fresh key value for `CreateKey`.
///
/// The value is a secret handed to a caller — a client presents it as the `key` parameter of
/// a Location data-plane call — but it is NOT a credential of this emulator and must never
/// be accepted as one. Nothing in a service may construct a secret itself, so the value is
/// cut from a secret minted by the one component that generates secrets, the emulator's
/// credential store, which is then removed from that store again: the caller gets the
/// secret, the emulator keeps no credential it would accept, and nothing accumulates per
/// call. Only the alphanumeric characters of that secret are kept, the store's secret
/// alphabet also holding characters a URL parameter would have to escape.
///
/// `None` when the store minted no secret, or one with fewer than
/// [`API_KEY_VALUE_CHARACTERS`] usable characters, which leaves the operation to refuse
/// rather than report a value it made up.
pub fn mint_api_key_value(store: &::emulator_server::CredentialStore) -> Option<String> {
    let minted = store.create(&::emulator_server::aws_credentials::AWS_SESSION);
    let value: String = minted
        .secret(::emulator_server::aws_credentials::SESSION_TOKEN)
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(API_KEY_VALUE_CHARACTERS)
        .collect();
    // The key value is not a credential of this emulator; see above.
    let _ = store.delete(&minted.id);
    (value.chars().count() == API_KEY_VALUE_CHARACTERS).then_some(value)
}

impl ApiKey {
    /// The `ExpireTime` a read reports for this key.
    ///
    /// `DescribeKeyResponse$ExpireTime` is REQUIRED, so a read reports an instant for every
    /// key — including one the create gave no expiry at all, which never stops authorizing
    /// calls: such a key is reported at [`NO_EXPIRY_INSTANT`], the farthest instant the
    /// wire's own timestamp form can spell, since that is the instant past which the key
    /// would stop authorizing calls and there is none.
    pub fn reported_expire_time(&self) -> EpochMillis {
        self.expire_time.unwrap_or(NO_EXPIRY_INSTANT)
    }

    /// The `Tags` member a key read projects, as every other resource read of this service
    /// projects its own ([`super::projected_tags`]).
    pub fn projected_tags(&self) -> Option<::std::collections::HashMap<String, String>> {
        super::projected_tags(&self.tags)
    }
}

/// The instant a key created with `NoExpiry` reports as its expiry: `9999-12-31T23:59:59Z`
/// in epoch milliseconds, the last instant the ISO 8601 `date-time` form this model's
/// timestamps are rendered in can spell.
pub const NO_EXPIRY_INSTANT: EpochMillis = 253_402_300_799_000;
