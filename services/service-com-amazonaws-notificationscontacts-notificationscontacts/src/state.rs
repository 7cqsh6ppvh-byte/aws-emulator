// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-notificationscontacts-notificationscontacts service.
//!
//! The service's only resource is the **email contact**. Every contact is stored
//! exactly once, keyed by its own ARN — the value `CreateEmailContact` hands back and
//! every other operation takes as its `@httpLabel` — so each operation reads and
//! writes the one record. The map is ordered, which is what lets
//! `ListEmailContacts` walk a stable total order and name, in its opaque `nextToken`,
//! the position the page that cut it STOPPED at — the last ARN that page reported, which
//! the next page resumes strictly beyond.
//!
//! The tags a create stores live on the record, so the
//! `TagResource`/`UntagResource`/`ListTagsForResource` slice reads and writes the
//! same map rather than a second copy.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::ops::types::{
    ConflictException, EmailContact, ResourceNotFoundException, ServiceQuotaExceededException,
    ValidationException, ValidationExceptionField,
};

/// The channel associations the sibling User Notifications store holds for a
/// contact of this service — what a delete of the contact has to drop with it.
pub mod notification_channels;

/// The one attribution record every state-changing call of this service leaves, so
/// each of them reaches the same recorder rather than one of them having its own.
pub mod audit;

/// The secret a paginated read authenticates its continuation tokens under, as the
/// workspace declares it once for every service.
///
/// Re-exported so this service's listing — and a suite that drives it — names the one
/// authenticator rather than a construction of its own.
pub use ::service_common::page_tokens::PageTokenKey;

/// Characters an email-contact id is built from.
///
/// Taken from the modelled `EmailContactArn` pattern, whose last segment is
/// `[a-z0-9]{27}`: `smithy_query(query="shape",shape="EmailContactArn")`.
const CONTACT_ID_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Length of the id segment of an email-contact ARN, from the same pattern.
pub const CONTACT_ID_LEN: usize = 27;

/// The resource portion an email-contact ARN carries before its id, from the same
/// modelled pattern.
pub const CONTACT_ARN_RESOURCE_PREFIX: &str = "emailcontact/";

/// The resource type this service's error shapes report in `resourceType`: the
/// resource word of the modelled `EmailContactArn` pattern.
pub const CONTACT_RESOURCE_TYPE: &str = "emailcontact";

/// The resource type reported for the ACTIVATION TOKEN of an email contact — the
/// separate resource `SendActivationCode` mints and `ActivateEmailContact` compares
/// against.
///
/// `ResourceNotFoundException$resourceType` is a free-form string
/// (`smithy_query(query="shape",shape="ResourceType")`), so this names the token
/// resource rather than the contact that holds it: the two 404s this service can
/// answer for one request are told apart by it.
pub const ACTIVATION_TOKEN_RESOURCE_TYPE: &str = "activation-token";

/// The resource type reported for the AWS ACCOUNT — the resource a PER-ACCOUNT quota of
/// this service is held against, and the resource an error reports when the account
/// itself is the one at fault rather than any record it holds.
///
/// `resourceType` is a free-form string here
/// (`smithy_query(query="shape",shape="ResourceType")`), so the word is the one AWS
/// itself spells the account resource with where it enumerates resource types — the
/// `account` member of the `ResourceType` enum of `pinpoint-sms-voice-v2` — rather than a
/// spelling of this emulator's own.
pub const ACCOUNT_RESOURCE_TYPE: &str = "account";

/// How this service NAMES the email-contact resource in a sentence it writes about it.
///
/// The resource `resourceType` reports is the machine word of the modelled ARN; a
/// message states the resource the way the service's own prose does, which is what tells
/// a reader WHICH resource a not-found is about.
pub const CONTACT_RESOURCE_TITLE: &str = "Email Contact";

/// How this service names the ACTIVATION TOKEN resource in such a sentence, beside
/// [`CONTACT_RESOURCE_TITLE`].
pub const ACTIVATION_TOKEN_RESOURCE_TITLE: &str = "Activation Token";

/// The ARN service namespace for this service (`arnNamespace`/sigv4 name
/// `notifications-contacts`).
pub const ARN_SERVICE: &str = "notifications-contacts";

/// Length of an activation code, from the modelled `Token` shape
/// (`len 7..7`, `^[a-z0-9]{7}$`):
/// `smithy_query(query="operation",operation="ActivateEmailContact")`.
pub const ACTIVATION_CODE_LEN: usize = 7;

/// The characters an activation code is built from: the class the modelled `Token`
/// pattern `^[a-z0-9]{7}$` admits (`smithy_query(query="shape",shape="Token")`), which
/// is the same class the contact id's own pattern names — so the two name ONE alphabet
/// rather than two copies of it. What they do NOT share is where their characters come
/// from: see [`fresh_activation_code`].
const ACTIVATION_CODE_ALPHABET: &[u8] = CONTACT_ID_ALPHABET;

/// How long an issued activation code stays usable, in milliseconds.
///
/// `ActivateEmailContactRequest$code` documents the lifetime — "Activation codes
/// expire after 12 hours and are generated by the SendActivationCode API action":
/// `smithy_query(query="doc",shape="ActivateEmailContactRequest",member="code")`. A
/// code whose issue instant is this far behind the current one is past its lifetime,
/// so the contact holds no activation token until a new send mints one.
pub const ACTIVATION_CODE_LIFETIME_MILLIS: i64 = 12 * 60 * 60 * 1_000;

/// How many activation attempts one issued activation code admits.
///
/// From the same documented member: "An email contact has a maximum of five
/// activation attempts." The budget belongs to the code, so the send that supersedes
/// one hands out a full budget with it.
pub const MAX_ACTIVATION_ATTEMPTS: u32 = 5;

/// `EmailContactStatus`' value for a contact that has not been activated yet.
///
/// One of the generated [`crate::ops::types::EMAIL_CONTACT_STATUS_VALUES`], which
/// carries exactly the values
/// `smithy_query(query="shape",shape="EmailContactStatus")` reports (`inactive`,
/// `active`).
pub const STATUS_INACTIVE: &str = "inactive";

/// `EmailContactStatus`' value for an activated contact, from the same catalog.
pub const STATUS_ACTIVE: &str = "active";

/// `ValidationExceptionReason`'s value for a request a named field made invalid,
/// from `smithy_query(query="shape",shape="ValidationExceptionReason")`.
pub const VALIDATION_REASON_FIELD: &str = "fieldValidationFailed";

/// The most tags one email contact may carry at a time.
///
/// The modelled `TagMap` is `len 0..200` (`smithy_query(query="shape",shape="TagMap")`)
/// and `ListTagsForResourceResponse$tags` reports the stored set through that very
/// shape, so a set grown past the bound could not be reported: `TagResource` refuses a
/// merge that would exceed it rather than persisting one.
pub const MAX_TAGS_PER_CONTACT: usize = 200;

/// The modelled `TagKey` pattern, verbatim
/// (`smithy_query(query="shape",shape="TagKey")`).
///
/// Stated here because it has to be applied by hand: see
/// [`satisfies_tag_key_pattern`].
pub const TAG_KEY_PATTERN: &str = r"^(?!aws:).{1,128}$";

/// The tag-key prefix [`TAG_KEY_PATTERN`]'s leading negative lookahead excludes: the
/// namespace AWS reserves for its own tags.
pub const RESERVED_TAG_KEY_PREFIX: &str = "aws:";

/// The fewest characters [`TAG_KEY_PATTERN`]'s `.{1,128}` admits — an empty key is not
/// a `TagKey`. `TagKey` carries no separate `@length`, so this bound lives only inside
/// the pattern.
pub const MIN_TAG_KEY_LEN: usize = 1;

/// The most characters [`TAG_KEY_PATTERN`]'s `.{1,128}` admits, from the same pattern.
pub const MAX_TAG_KEY_LEN: usize = 128;

/// The characters a modelled `@pattern`'s `.` does NOT match.
///
/// A Smithy `@pattern` is an ECMA-262 regular expression, and there `.` matches every
/// character except a LINE TERMINATOR: line feed, carriage return, line separator and
/// paragraph separator. A value carrying any of them therefore cannot be matched by a
/// `.` of such an expression, however many characters it has — so a key carrying one is
/// not `.{1,128}` ([`TAG_KEY_PATTERN`]) and an address carrying one is not `(.+)@(.+)`
/// ([`EMAIL_CONTACT_ADDRESS_PATTERN`]).
///
/// Stated once for every pattern this service applies by hand, because the engine the
/// framework's centralized constraint walk compiles a `@pattern` with — the `regex`
/// crate — reads `.` as every character except a line FEED alone, so the other three are
/// admitted there whatever the modelled expression says.
pub const PATTERN_DOT_EXCLUDED_CHARS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];

/// Whether `key` satisfies the modelled `TagKey` `@pattern` ([`TAG_KEY_PATTERN`]).
///
/// This one modelled constraint cannot be left to the framework's centralized
/// constraint walk, for two independent reasons, both in
/// `vendor/smithy-schema-server/src/constraints.rs`: the walk does not capture a map
/// KEY's constraints at all ("Map *keys* are not covered"), and the pattern opens with
/// the negative lookahead `(?!aws:)`, which the `regex` crate cannot compile — and a
/// `@pattern` that fails to compile is treated there as matching EVERY value. So the
/// pattern is applied here instead, by every operation that accepts a tag key
/// (`CreateEmailContact` and `TagResource` through `tags`, `UntagResource` through
/// `tagKeys`), and the 1..128 character bound travels with it because `TagKey` carries
/// no separate `@length`.
///
/// It is applied as the pattern's independent parts rather than by pulling in a
/// look-around regex engine, because the pattern's ONLY look-around is that leading
/// `(?!aws:)`, which states exactly "the key does not begin with
/// [`RESERVED_TAG_KEY_PREFIX`]" — a prefix test, case-SENSITIVE because the pattern is
/// (`AWS:` is admitted by it). What remains is `.{1,128}` anchored at both ends: 1 to
/// 128 characters, counted as the Unicode scalar values `.` matches, none of them one of
/// the [`PATTERN_DOT_EXCLUDED_CHARS`] it does not.
///
/// WHICH of those parts a key broke is deliberately not reported: the model declares ONE
/// expression for this member, so a key outside it is refused with that expression —
/// see [`pattern_validation_failure`] — exactly as a `@pattern` the walk could apply is.
pub fn satisfies_tag_key_pattern(key: &str) -> bool {
    !key.starts_with(RESERVED_TAG_KEY_PREFIX)
        && (MIN_TAG_KEY_LEN..=MAX_TAG_KEY_LEN).contains(&key.chars().count())
        && !carries_excluded_char(key)
}

/// `Ok` when every KEY of a `TagMap` member in `keys` satisfies [`TAG_KEY_PATTERN`],
/// else the modelled 400 blaming that member.
///
/// For a handler whose tag map is the only member it applies a pattern to by hand. One
/// that applies several hands [`refuse_pattern_violations`] what
/// [`tag_map_key_violations`] and its siblings found together, so one request is refused
/// once whichever of them it broke.
pub fn check_tag_map_keys<'a, I>(member: &str, keys: I) -> Result<(), ValidationException>
where
    I: IntoIterator<Item = &'a str>,
{
    refuse_pattern_violations(&tag_map_key_violations(member, keys))
}

/// Every violation of [`TAG_KEY_PATTERN`] a `TagMap` member carrying `keys` has — at most
/// one, for the reason below.
///
/// `member` is the map member the keys arrived through (`tags`), and that member is the
/// path a clause blames: the centralized walk visits no map key at all, so there is no
/// element position of its spelling to name, and several refused keys of ONE map are
/// therefore one violation of that member rather than a clause each. It is stated for the
/// lexicographically first of them, so one request always reads the same way however the
/// map happened to hand its keys over.
pub fn tag_map_key_violations<'a, I>(member: &str, keys: I) -> Vec<PatternViolation>
where
    I: IntoIterator<Item = &'a str>,
{
    let refused = keys
        .into_iter()
        .filter(|key| !satisfies_tag_key_pattern(key))
        .min();
    pattern_violations(TAG_KEY_PATTERN, refused.map(|_| member.to_string()))
}

/// `Ok` when every ELEMENT of a `TagKeys` member in `keys` satisfies
/// [`TAG_KEY_PATTERN`], else the modelled 400 stating every offending one.
pub fn check_tag_key_list<'a, I>(member: &str, keys: I) -> Result<(), ValidationException>
where
    I: IntoIterator<Item = &'a str>,
{
    refuse_pattern_violations(&tag_key_list_violations(member, keys))
}

/// Every violation of [`TAG_KEY_PATTERN`] a `TagKeys` member carrying `keys` has: one per
/// offending ELEMENT.
///
/// A list arrives in the order the caller wrote it, and the centralized walk names a list
/// element by the member, its 1-based position and the step into the collection
/// (`names.2.member`), so each violation blames the position the request wrote the key at
/// — the same position the walk would have named had it been able to apply this pattern.
/// The walk collects a violation for EVERY element it refuses, so a list carrying several
/// refused keys carries one violation each rather than only its first.
pub fn tag_key_list_violations<'a, I>(member: &str, keys: I) -> Vec<PatternViolation>
where
    I: IntoIterator<Item = &'a str>,
{
    pattern_violations(
        TAG_KEY_PATTERN,
        keys.into_iter()
            .enumerate()
            .filter(|(_, key)| !satisfies_tag_key_pattern(key))
            .map(|(index, _)| element_path(member, index + 1)),
    )
}

/// The path the framework's own path spelling gives the `position`-th (1-based) element
/// of the list member `member`.
fn element_path(member: &str, position: usize) -> String {
    ::aws_smithy_schema_server::constraints::path::join(&[
        member.to_string(),
        ::aws_smithy_schema_server::constraints::path::element(position),
    ])
}

/// One value a `@pattern` this service applies by hand does not admit: the member path a
/// clause blames, and the modelled expression the value broke.
///
/// A check hands these BACK rather than refusing on its own, so a caller applying several
/// of this service's hand-applied patterns to one request answers it with ONE refusal
/// stating each violation — which is what the centralized walk does with the violations of
/// a request that breaks several constraints IT can apply: it collects them all and states
/// them in one envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternViolation {
    /// The member path a clause blames, spelled the way the framework spells one: a
    /// member names itself, and a collection element names its position too (see
    /// [`element_path`]).
    path: String,
    /// The modelled expression the value broke, as the model writes it.
    pattern: &'static str,
}

/// One [`PatternViolation`] of `pattern` per member path in `paths`.
///
/// The one constructor, so a check states WHICH paths broke the expression and nothing
/// about how the refusal reads.
fn pattern_violations<I>(pattern: &'static str, paths: I) -> Vec<PatternViolation>
where
    I: IntoIterator<Item = String>,
{
    paths
        .into_iter()
        .map(|path| PatternViolation { path, pattern })
        .collect()
}

/// `Ok` when `offences` is empty, else the ONE modelled 400 that
/// [`pattern_validation_failure`] words for every violation they carry.
///
/// The ONE refusal path for the `@pattern`s this service has to apply by hand, so no
/// caller of it can word such a refusal its own way — and a caller that applies several
/// of them judges them all and refuses once, rather than answering for the first and
/// leaving the rest for a second round trip. It carries the paths and not the offending
/// values, because a clause states the member and the constraint and never the value.
pub fn refuse_pattern_violations(offences: &[PatternViolation]) -> Result<(), ValidationException> {
    if offences.is_empty() {
        return Ok(());
    }
    Err(pattern_validation_failure(offences))
}

/// The modelled `EmailContactName` pattern, verbatim
/// (`smithy_query(query="shape",shape="EmailContactName")`).
///
/// Stated here because this one, too, has to be applied by hand: see
/// [`satisfies_email_contact_name_pattern`].
pub const EMAIL_CONTACT_NAME_PATTERN: &str = r"[\w-.~]+";

/// The characters [`EMAIL_CONTACT_NAME_PATTERN`]'s class admits BESIDE `\w`.
///
/// A Smithy `@pattern` is an ECMA-262 regular expression, and there a `-` between two
/// class items that are not both single characters is a LITERAL `-` rather than a range
/// operator — so `[\w-.~]` is the union of `\w`, `-`, `.` and `~`, the unreserved
/// characters of a URI. The `regex` crate reads the same text as the range `\w`-`.`,
/// whose start is not a single codepoint, so it refuses to compile it at all.
pub const EMAIL_CONTACT_NAME_LITERAL_CHARS: [char; 3] = ['-', '.', '~'];

/// Whether `character` is one [`EMAIL_CONTACT_NAME_PATTERN`]'s class admits: an ECMA-262
/// `\w` — an ASCII letter, an ASCII digit or an underscore, that class being ASCII-only
/// there, so a letter of another script is not one — or one of
/// [`EMAIL_CONTACT_NAME_LITERAL_CHARS`].
fn is_email_contact_name_char(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || character == '_'
        || EMAIL_CONTACT_NAME_LITERAL_CHARS.contains(&character)
}

/// Whether `name` satisfies the modelled `EmailContactName` `@pattern`
/// ([`EMAIL_CONTACT_NAME_PATTERN`]).
///
/// This modelled constraint cannot be left to the framework's centralized constraint
/// walk either: the walk compiles a `@pattern` with the `regex` crate, which rejects this
/// expression's character class outright (see [`EMAIL_CONTACT_NAME_LITERAL_CHARS`]), and
/// a `@pattern` that fails to compile is treated there as matching EVERY value. So the
/// expression is applied here instead, by the one operation that accepts a name
/// (`CreateEmailContact`), as the class it is: every character of the value is one
/// [`is_email_contact_name_char`] admits, and the `+` quantifier wants at least one of
/// them (the member's own `@length` 1..64 refuses an empty value at the boundary too).
///
/// It holds over the WHOLE value, which is what the service enforces: a value merely
/// CARRYING a run of admitted characters — `oncall primary`, say — is refused, the way
/// the modelled expression's own anchored siblings are.
pub fn satisfies_email_contact_name_pattern(name: &str) -> bool {
    !name.is_empty() && name.chars().all(is_email_contact_name_char)
}

/// Every violation of the modelled `EmailContactName` `@pattern` a `name` arriving
/// through `member` has — one when the value is outside
/// [`EMAIL_CONTACT_NAME_PATTERN`], none otherwise.
///
/// `member` is the member the caller named, so a clause blames what the request wrote
/// rather than the shape behind it.
pub fn email_contact_name_violations(member: &str, name: &str) -> Vec<PatternViolation> {
    pattern_violations(
        EMAIL_CONTACT_NAME_PATTERN,
        (!satisfies_email_contact_name_pattern(name)).then(|| member.to_string()),
    )
}

/// The modelled `EmailContactAddress` pattern, verbatim
/// (`smithy_query(query="shape",shape="EmailContactAddress")`).
///
/// Stated here because this one, too, has to be applied by hand: see
/// [`satisfies_email_contact_address_pattern`].
pub const EMAIL_CONTACT_ADDRESS_PATTERN: &str = r"^(.+)@(.+)$";

/// The character [`EMAIL_CONTACT_ADDRESS_PATTERN`] requires between its two `.+` runs.
pub const EMAIL_CONTACT_ADDRESS_SEPARATOR: char = '@';

/// Whether `address` satisfies the modelled `EmailContactAddress` `@pattern`
/// ([`EMAIL_CONTACT_ADDRESS_PATTERN`]).
///
/// The framework's centralized constraint walk compiles this expression and applies it,
/// but it compiles it with the `regex` crate, whose `.` excludes a line FEED alone —
/// where the modelled ECMA-262 expression's `.` excludes every one of the
/// [`PATTERN_DOT_EXCLUDED_CHARS`]. So a value carrying a carriage return, a line
/// separator or a paragraph separator satisfies the compiled expression while the
/// modelled one excludes it, and the member that reports the stored value back
/// (`EmailContact$address`) declares that same modelled expression. The expression is
/// therefore applied here as the parts it is, by the one operation that accepts an
/// address (`CreateEmailContact`): no character of the value is one `.` does not match,
/// and `(.+)@(.+)` anchored at both ends wants a [`EMAIL_CONTACT_ADDRESS_SEPARATOR`]
/// with at least one such character on each side of it.
///
/// WHICH part a value broke is deliberately not reported, for the reason
/// [`satisfies_tag_key_pattern`] gives: the model declares ONE expression for this
/// member, so a value outside it is refused with that expression.
pub fn satisfies_email_contact_address_pattern(address: &str) -> bool {
    if carries_excluded_char(address) {
        return false;
    }
    let characters = address.chars().count();
    address
        .chars()
        .enumerate()
        .any(|(position, character)| {
            character == EMAIL_CONTACT_ADDRESS_SEPARATOR
                && position > 0
                && position + 1 < characters
        })
}

/// Every violation of the modelled `EmailContactAddress` `@pattern` an `address` arriving
/// through `member` has — one when the value is outside
/// [`EMAIL_CONTACT_ADDRESS_PATTERN`], none otherwise.
///
/// `member` is the member the caller named, so a clause blames what the request wrote
/// rather than the shape behind it.
pub fn email_contact_address_violations(member: &str, address: &str) -> Vec<PatternViolation> {
    pattern_violations(
        EMAIL_CONTACT_ADDRESS_PATTERN,
        (!satisfies_email_contact_address_pattern(address)).then(|| member.to_string()),
    )
}

/// Whether `value` carries a character a modelled `@pattern`'s `.` does not match (one of
/// the [`PATTERN_DOT_EXCLUDED_CHARS`]) — the one test every pattern applied here shares.
fn carries_excluded_char(value: &str) -> bool {
    value
        .chars()
        .any(|character| PATTERN_DOT_EXCLUDED_CHARS.contains(&character))
}

/// The most email contacts one account may hold: the service's PUBLISHED per-account
/// email-contact quota.
///
/// SOURCE: the quota AWS User Notifications Contacts publishes per account for email
/// contacts (10), which the Service Quotas emulator publishes for [`ARN_SERVICE`] under
/// [`EMAIL_CONTACTS_QUOTA_NAME`]. No cross-crate dependency links the two, so keep this
/// in step with the `notifications-contacts` row of `seed_quota_catalog` in
/// `services/service-com-amazonaws-servicequotas-servicequotasv20190624/src/state.rs`
/// (each side has a test pinning it).
///
/// The ceiling a create is refused at is the quota the service publishes, so the
/// eleventh contact an account asks for is the modelled
/// `ServiceQuotaExceededException` (HTTP 402) rather than a stored record. Because that
/// quota bounds the one growth site — a record is created only by a caller and
/// reclaimed only by an explicit `DeleteEmailContact` — the store stays finite for the
/// same reason the service's own does.
pub const MAX_EMAIL_CONTACTS: usize = 10;

/// The name Service Quotas publishes the [`MAX_EMAIL_CONTACTS`] quota under.
pub const EMAIL_CONTACTS_QUOTA_NAME: &str = "Email contacts per account";

/// The quota the email-contact count is charged against, as
/// `ServiceQuotaExceededException$quotaCode` names it and as the Service Quotas emulator
/// publishes it for [`ARN_SERVICE`].
///
/// Service Quotas also mints an opaque `L-` code of its own for every quota AWS
/// publishes, and that namespace is AWS's ALONE to mint into: a code of that form this
/// emulator made up would name a quota AWS never published and resolve nothing. Where
/// no AWS-minted code is citable, a service's own refusal therefore reports the
/// DESCRIPTIVE code — [`EMAIL_CONTACTS_QUOTA_NAME`]'s words joined as one identifier —
/// which is the code the Service Quotas catalog publishes the same quota under, so a
/// client that reads this refusal finds the quota under the code the refusal named.
pub const EMAIL_CONTACTS_QUOTA_CODE: &str = "EmailContactsPerAccount";

/// The modelled 402 for a create an account holding `held` contacts may not make,
/// [`MAX_EMAIL_CONTACTS`] being what it may hold.
///
/// Every member the model marks `@required` carries the identity its documentation
/// names, and the `resourceId`/`resourceType` pair is ONE identity split in two: both
/// members are documented for "the resource that exceeds the service quota", so the type
/// is the type of the resource the id names. The quota counts the email contacts of ONE
/// account and the refused create stored nothing, so the resource that exceeds it is the
/// ACCOUNT rather than a contact that does not exist: `resourceId` is the account's id
/// and `resourceType` is [`ACCOUNT_RESOURCE_TYPE`], never the contact type, which would
/// tell a client reading the pair that an account id is an email contact.
/// `serviceCode`/`quotaCode` name the pair Service Quotas publishes this quota under. The
/// sentence states what the shape itself documents — "Request would cause a service quota
/// to be exceeded" — naming the quota that stands in the way and the value this account
/// is held to.
pub fn email_contacts_quota_exceeded(held: usize) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: format!(
            "The request would cause the {EMAIL_CONTACTS_QUOTA_NAME} quota of \
             {MAX_EMAIL_CONTACTS} to be exceeded; this account holds {held}"
        ),
        resource_id: ::engine::emulator_account_id().to_string(),
        resource_type: ACCOUNT_RESOURCE_TYPE.to_string(),
        service_code: ARN_SERVICE.to_string(),
        quota_code: EMAIL_CONTACTS_QUOTA_CODE.to_string(),
    }
}

/// The activation token outstanding for one email contact: the code the last
/// `SendActivationCode` minted, the instant it was minted, and how much of its
/// attempt budget the activations since have spent.
///
/// The three travel together because both documented bounds on a code
/// ([`ACTIVATION_CODE_LIFETIME_MILLIS`] and [`MAX_ACTIVATION_ATTEMPTS`]) are bounds on
/// the ONE code a send issued: superseding the code restarts both.
#[derive(Debug, Clone)]
pub struct ActivationToken {
    /// The `^[a-z0-9]{7}$` code an activation is compared against.
    pub code: String,
    /// When this code was issued, in milliseconds since the Unix epoch.
    pub issued_at_millis: i64,
    /// How many activation attempts have already been made against this code.
    pub attempts: u32,
}

impl ActivationToken {
    /// A freshly issued token: a full attempt budget, and a lifetime running from
    /// `issued_at_millis`.
    pub fn issued(code: String, issued_at_millis: i64) -> Self {
        Self {
            code,
            issued_at_millis,
            attempts: 0,
        }
    }

    /// Whether this code's [`ACTIVATION_CODE_LIFETIME_MILLIS`] lifetime has run out by
    /// `now_millis`. The lifetime is the span the code is usable FOR, so a code whose
    /// whole lifetime has elapsed is past it.
    pub fn has_expired(&self, now_millis: i64) -> bool {
        now_millis.saturating_sub(self.issued_at_millis) >= ACTIVATION_CODE_LIFETIME_MILLIS
    }

    /// Whether this code's [`MAX_ACTIVATION_ATTEMPTS`] attempt budget is spent.
    pub fn budget_is_spent(&self) -> bool {
        self.attempts >= MAX_ACTIVATION_ATTEMPTS
    }

    /// Whether this token is still the one an activation is compared against at
    /// `now_millis`: inside both of the bounds its code documents.
    pub fn is_outstanding(&self, now_millis: i64) -> bool {
        !self.has_expired(now_millis) && !self.budget_is_spent()
    }

    /// Spend one of this code's [`MAX_ACTIVATION_ATTEMPTS`] attempts.
    pub fn record_attempt(&mut self) {
        self.attempts = self.attempts.saturating_add(1);
    }
}

/// One stored email contact: every member `EmailContact` reports, plus the tags the
/// tagging operations will key off its ARN and the activation code
/// `SendActivationCode` issued for it.
#[derive(Debug, Clone, Default)]
pub struct EmailContactRecord {
    /// The contact's ARN: this record's store key and the label every other
    /// operation addresses it by.
    pub arn: String,
    pub name: String,
    /// The email address the create supplied as `emailAddress`; the wire shape
    /// reports it as `address`.
    pub address: String,
    /// One of [`EMAIL_CONTACT_STATUS_VALUES`].
    pub status: String,
    /// Creation time, in milliseconds since the Unix epoch.
    pub creation_time_millis: i64,
    /// Last-update time, in milliseconds since the Unix epoch.
    pub update_time_millis: i64,
    /// Tags attached to this contact, keyed by tag key. Bounded by
    /// [`MAX_TAGS_PER_CONTACT`].
    pub tags: BTreeMap<String, String>,
    /// The activation token the last `SendActivationCode` stored, present only once
    /// one was issued. Kept after a successful activation so re-activating with the
    /// same code is idempotent.
    pub activation_token: Option<ActivationToken>,
}

impl EmailContactRecord {
    /// This record as the modelled `EmailContact` wire shape.
    pub fn to_wire(&self) -> EmailContact {
        EmailContact {
            arn: self.arn.clone(),
            name: self.name.clone(),
            address: self.address.clone(),
            status: self.status.clone(),
            creation_time: wire_timestamp(self.creation_time_millis),
            update_time: wire_timestamp(self.update_time_millis),
        }
    }

    /// Whether this contact has been activated.
    pub fn is_active(&self) -> bool {
        self.status == STATUS_ACTIVE
    }
}

/// Per-service state for com-amazonaws-notificationscontacts-notificationscontacts.
/// A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsNotificationscontactsNotificationscontactsState {
    /// Every email contact, keyed by its ARN. A `BTreeMap` so `ListEmailContacts`
    /// walks a stable, total order and a page token can name the last ARN the page that
    /// cut it reported, the position the next page resumes strictly beyond.
    pub contacts: BTreeMap<String, EmailContactRecord>,
    /// Mixed into each generated contact id so two creates in the same nanosecond
    /// differ. It is an id generator's sequence number and nothing else: no value this
    /// service WITHHOLDS is drawn from it (see [`fresh_activation_code`]).
    id_counter: u64,
    /// The last instant this store handed out, so a change recorded after an
    /// earlier one always carries a strictly later timestamp — the real service's
    /// finer clock gives the same guarantee, and the millisecond resolution of
    /// `creationTime`/`updateTime` on the wire would otherwise collapse two changes
    /// made inside one millisecond into the same value.
    last_instant_millis: i64,
    /// The secret this store's `nextToken` values are authenticated under, never
    /// reported ([`PageTokenKey`], whose own `Debug` renders nothing of it, so this
    /// struct's derived one reveals nothing either).
    ///
    /// Drawn from the system's randomness, not zeroed: this struct's derived `Default`
    /// is what builds the store, and [`PageTokenKey`]'s own `Default` is its
    /// `new()` — a fresh key per store.
    page_token_key: PageTokenKey,
}

impl ComAmazonawsNotificationscontactsNotificationscontactsState {
    /// The contact `arn` names, for a reporting operation.
    pub fn contact(&self, arn: &str) -> Option<&EmailContactRecord> {
        self.contacts.get(arn)
    }

    /// The contact `arn` names, for an operation the spec says mutates it.
    ///
    /// `arn` is this record's identity — it is the store key — so it must not be
    /// reassigned through this handle; no operation needs to.
    pub fn contact_mut(&mut self, arn: &str) -> Option<&mut EmailContactRecord> {
        self.contacts.get_mut(arn)
    }

    /// Store a newly created contact.
    pub fn insert_contact(&mut self, contact: EmailContactRecord) {
        self.contacts.insert(contact.arn.clone(), contact);
    }

    /// Remove the contact `arn` names, with its tags and activation code. `None`
    /// when nothing matched.
    pub fn remove_contact(&mut self, arn: &str) -> Option<EmailContactRecord> {
        self.contacts.remove(arn)
    }

    /// A 27-character lowercase-alphanumeric id no stored contact is using.
    pub fn fresh_contact_id(&mut self) -> String {
        for _ in 0..1024 {
            let candidate = self.draw(CONTACT_ID_LEN);
            if !self.contacts.contains_key(&contact_arn(&candidate)) {
                return candidate;
            }
        }
        // Bounded fallback, so a pathological clock can never spin here: the
        // zero-padded decimals are also `[a-z0-9]{27}`, and there are always more of
        // them than there are stored contacts.
        (0u64..=self.contacts.len() as u64)
            .map(|n| format!("{n:027}"))
            .find(|id| !self.contacts.contains_key(&contact_arn(id)))
            .unwrap_or_else(|| format!("{:027}", self.contacts.len()))
    }

    /// The secret this store's continuation tokens are authenticated under.
    ///
    /// Handed out by value — [`PageTokenKey`] is `Copy` — so a listing takes the key off
    /// the store and goes on to borrow the records it is about to report in the same
    /// call.
    pub fn page_token_key(&self) -> PageTokenKey {
        self.page_token_key
    }


    /// Now, in milliseconds since the Unix epoch, and strictly later than every
    /// instant this store has already handed out.
    pub fn next_instant_millis(&mut self) -> i64 {
        self.last_instant_millis = now_epoch_millis().max(self.last_instant_millis + 1);
        self.last_instant_millis
    }

    /// Now, in milliseconds since the Unix epoch, on the same timeline the instants
    /// this store hands out lie on — never earlier than one of them — and RECORDING
    /// nothing.
    ///
    /// Read by an operation that compares a STORED instant against the clock: a stored
    /// instant came from [`Self::next_instant_millis`], so the elapsed span between the
    /// two is only meaningful when both are read off that one timeline.
    pub fn current_instant_millis(&self) -> i64 {
        now_epoch_millis().max(self.last_instant_millis)
    }

    /// `len` characters for a PUBLIC identifier, drawn from [`CONTACT_ID_ALPHABET`].
    ///
    /// What an identifier owes its holder is that no two name one resource, which is
    /// what the per-store sequence number and the clock reading below give it; being
    /// hard to GUESS is not one of its requirements, because the service hands every id
    /// it mints straight back to the caller that asked for it. A value the service
    /// withholds instead has exactly that requirement, and does not come from here:
    /// [`fresh_activation_code`] draws one from the system's random generator.
    fn draw(&mut self, len: usize) -> String {
        self.id_counter = self.id_counter.wrapping_add(1);
        let mut state = now_nanos() ^ self.id_counter.rotate_left(17);
        (0..len)
            .map(|_| {
                let roll = splitmix64(&mut state);
                CONTACT_ID_ALPHABET[(roll % CONTACT_ID_ALPHABET.len() as u64) as usize] as char
            })
            .collect()
    }
}

/// The byte values a uniform draw over [`ACTIVATION_CODE_ALPHABET`] uses: the whole
/// multiples of the alphabet's size that fit in one byte. A byte at or above this is
/// discarded, which is what makes every character of a code equally likely.
const UNIFORM_DRAW_CEILING: usize = 256 - 256 % ACTIVATION_CODE_ALPHABET.len();

/// How many rounds of [`ACTIVATION_CODE_LEN`] random bytes a draw may ask for before it
/// gives up and reports that the generator could not be read.
///
/// A round is short of a full code only when one of its bytes was discarded, so the
/// rounds here leave an enormous margin over the one round a code needs; the bound is
/// here so the draw terminates whatever the generator answers, not because it is
/// expected to be reached.
const UNIFORM_DRAW_ROUNDS: usize = 16;

/// A fresh `^[a-z0-9]{7}$` activation code, or `None` when the system's random
/// generator could not be read — which a handler answers with a modelled server error
/// rather than with a code a caller could have produced.
///
/// The code is the ONE value this service mints and then WITHHOLDS: the real service
/// delivers it only to the mailbox the contact names, and presenting it is what proves a
/// caller reached that mailbox. So every character of it comes from the system's random
/// generator — the same source this store's other withheld value, the secret its
/// continuation tokens are authenticated under, is filled from — and none of it from the
/// clock or from a sequence number, both of which a caller can reconstruct.
///
/// The characters are drawn UNIFORMLY over [`ACTIVATION_CODE_ALPHABET`]: a byte that
/// does not fall in a whole number of alphabets is discarded ([`UNIFORM_DRAW_CEILING`])
/// rather than folded in with `%`, which would make the first few characters of the
/// alphabet likelier than the rest and shrink the space a guess has to cover below the
/// `36^7` the modelled pattern describes.
pub fn fresh_activation_code() -> Option<String> {
    let mut code = String::with_capacity(ACTIVATION_CODE_LEN);
    // Bounded, so an exhausted generator can never spin here: every round asks for
    // enough bytes to fill a whole code, and a round yields a character for all but
    // `256 - UNIFORM_DRAW_CEILING` of the 256 byte values.
    for _ in 0..UNIFORM_DRAW_ROUNDS {
        if code.len() == ACTIVATION_CODE_LEN {
            break;
        }
        let mut bytes = [0_u8; ACTIVATION_CODE_LEN];
        ::ring::rand::SecureRandom::fill(&::ring::rand::SystemRandom::new(), &mut bytes).ok()?;
        for byte in bytes {
            if code.len() == ACTIVATION_CODE_LEN {
                break;
            }
            let roll = usize::from(byte);
            if roll < UNIFORM_DRAW_CEILING {
                code.push(char::from(
                    ACTIVATION_CODE_ALPHABET[roll % ACTIVATION_CODE_ALPHABET.len()],
                ));
            }
        }
    }
    (code.len() == ACTIVATION_CODE_LEN).then_some(code)
}

/// The ARN of the email contact `id`.
///
/// The modelled `EmailContactArn` carries an EMPTY region field
/// (`arn:aws:notifications-contacts::[0-9]{12}:emailcontact/...`), the way a global
/// resource's ARN does, so no region is interpolated.
pub fn contact_arn(id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        "",
        &format!("{CONTACT_ARN_RESOURCE_PREFIX}{id}"),
    )
}

/// The id segment of an email-contact ARN, or `None` when `candidate` is not an ARN
/// of this service's email-contact resource.
///
/// Every field must match what this emulator mints, so an ARN naming another
/// partition, service or account is not one of ours even when its id segment is
/// well formed.
pub fn contact_id_from_arn(candidate: &str) -> Option<&str> {
    let id = candidate
        .strip_prefix(&contact_arn(""))
        .filter(|id| id.len() == CONTACT_ID_LEN)?;
    id.bytes()
        .all(|b| CONTACT_ID_ALPHABET.contains(&b))
        .then_some(id)
}

/// The modelled 404 for the `title` resource named by `arn`, which this store does not
/// hold, reported under `resource_type`.
///
/// The ONE place this service words the MODELLED not-found: every resource of its OWN that
/// an operation resolves — the email contact and the activation token — is reported with the
/// same sentence (the resource as this service names it, the ARN the request carried, and
/// the fact that nothing resolves it), so a caller reads one template whichever of them went
/// missing.
///
/// The ARN-addressed TAG operations are not worded here, because their refusal is not this
/// service's: they are served by the shared tagging frontend in front of it, which answers
/// its own shape with its own fixed sentence — [`tagged_resource_not_found`] below. So a
/// caller of this service reads TWO not-found templates, one per plane, and which one it
/// gets follows from which plane answered rather than from which resource went missing.
fn resource_not_found(title: &str, arn: &str, resource_type: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: format!("{title} with arn {arn} not found"),
        resource_id: arn.to_string(),
        resource_type: resource_type.to_string(),
    }
}

/// The modelled 404 for an email contact this store does not hold.
pub fn contact_not_found(arn: &str) -> ResourceNotFoundException {
    resource_not_found(CONTACT_RESOURCE_TITLE, arn, CONTACT_RESOURCE_TYPE)
}

/// The wire error CODE the ARN-addressed TAG operations of this service answer for an ARN
/// that names no resource.
///
/// It is NOT the `ResourceNotFoundException` the rest of this service answers and the model
/// declares for those three operations: a tag call addresses ANY taggable resource through
/// one ARN member and is served by the shared tagging frontend in front of this service, so
/// the refusal a tag call gets for an ARN that resolves to nothing is that frontend's own
/// `NotFoundException`. That shape is in no operation's modelled error set, so the refusal
/// travels through [`crate::scaffolded::Scaffolded::unmodeled`].
///
/// Taken from the workspace's one reading of that frontend's vocabulary
/// ([`::service_common::tagging_refusal`]) rather than spelled again here, because the same
/// frontend fronts several services and the class a client branches on is the frontend's,
/// not this service's.
pub const TAGGING_NOT_FOUND_CODE: &str =
    ::service_common::tagging_refusal::TAG_NOT_FOUND_ERROR_CODE;

/// The HTTP status that refusal carries, which is this service's OWN: a tag call this
/// service's frontend resolves to no email contact is answered 404, the status of the
/// missing resource it looked for, so the status is the one thing not taken from the shared
/// reading above.
pub const TAGGING_NOT_FOUND_STATUS: u16 = 404;

/// What the tag plane states for a resource it holds no record of: FIXED text, naming
/// neither the resource it looked for nor the ARN the request asked about.
///
/// The frontend addresses every taggable resource type through the one ARN member, so its
/// sentence names no resource type and carries nothing the request sent. Taken from the
/// shared reading for the same reason the code above is.
const TAGGED_RESOURCE_NOT_FOUND: &str = ::service_common::tagging_refusal::TAG_NOT_FOUND_MESSAGE;

/// The refusal the TAG PLANE answers for a resource this store does not hold — the one
/// lookup `TagResource`, `UntagResource` and `ListTagsForResource` share.
///
/// Shared by every operation that resolves a resource by tag ARN, so the three cannot answer
/// it differently. The code is not the modelled shape's, which is why this goes out through
/// the unmodelled channel rather than through [`contact_not_found`] — whose sentence, and
/// whose `resourceId` / `resourceType` members, belong to the refusal the CONTACT operations
/// of this service answer.
pub fn tagged_resource_not_found<E>() -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::unmodeled(
        TAGGING_NOT_FOUND_CODE,
        TAGGING_NOT_FOUND_STATUS,
        TAGGED_RESOURCE_NOT_FOUND,
    )
}

/// The modelled 404 for an email contact that holds no outstanding activation token.
///
/// An activation token is a resource of its own, minted only by `SendActivationCode`
/// (`ActivateEmailContactRequest$code`: codes "are generated by the SendActivationCode
/// API action"), so a contact for which none was ever issued has no token resource to
/// compare a submitted code against. That is a missing resource, not a malformed
/// field.
///
/// A token that has run past [`ACTIVATION_CODE_LIFETIME_MILLIS`] or spent its
/// [`MAX_ACTIVATION_ATTEMPTS`] budget is no longer outstanding either: the contact
/// again has no token for a code to be compared against until a new send mints one, so
/// it is the same missing resource.
pub fn activation_token_not_found(arn: &str) -> ResourceNotFoundException {
    resource_not_found(
        ACTIVATION_TOKEN_RESOURCE_TITLE,
        arn,
        ACTIVATION_TOKEN_RESOURCE_TYPE,
    )
}

/// The modelled 409 for a contact whose current state refuses `why`.
pub fn contact_conflict(arn: &str, why: String) -> ConflictException {
    ConflictException {
        message: why,
        resource_id: arn.to_string(),
        resource_type: CONTACT_RESOURCE_TYPE.to_string(),
    }
}

/// The modelled 400 blaming one named input member.
pub fn field_validation_failure(member: &str, why: &str) -> ValidationException {
    ValidationException {
        message: format!("{member} {why}"),
        reason: VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: member.to_string(),
            message: why.to_string(),
        }]),
    }
}

/// The input member an activation code arrives through, and the member a code that
/// disagrees with the stored token is blamed on.
const ACTIVATION_CODE_MEMBER: &str = "code";

/// The modelled 400 for a well-formed activation code that is not the one the activation
/// token outstanding for `arn` holds.
///
/// The sentence states the comparison that failed — the token the request submitted
/// against the one this service stored for the contact — and names the contact by the ARN
/// the request carried, so the refusal is told apart from the 404 a contact holding NO
/// token answers ([`activation_token_not_found`]) by its words as well as its status. The
/// submitted code is `@sensitive` and is never part of it.
pub fn activation_token_mismatch(arn: &str) -> ValidationException {
    let stated = format!(
        "Input token did not match stored {ACTIVATION_TOKEN_RESOURCE_TITLE} for arn {arn}"
    );
    ValidationException {
        message: stated.clone(),
        reason: VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: ACTIVATION_CODE_MEMBER.to_string(),
            message: stated,
        }]),
    }
}

/// The modelled 400 for values outside the `@pattern`s their members declare: EVERY
/// violation `offences` carries, stated in one answer.
///
/// The sentence is NOT written here: the expression a clause advertises, the clause, the
/// envelope and the requirement half are the framework's and the cross-service
/// validation-message renderings', so a `@pattern` this service has to apply itself is
/// refused in exactly the words a `@pattern` the centralized walk could apply is. That
/// holds of how MANY constraints one answer states as much as of each clause: the
/// envelope is rendered over every violation of the request — with the count word and the
/// separator the framework's own envelope carries — exactly as the walk's is over the
/// violations one walk collected. No clause of this service states the value that broke
/// the constraint, so none is passed here.
///
/// The clause count is BOUNDED by the ceiling the framework's own walk collects under, so
/// the size of a refusal stays a constant of this crate rather than something one request
/// chooses by writing a longer collection.
fn pattern_validation_failure(offences: &[PatternViolation]) -> ValidationException {
    // The expression a clause advertises, the clause itself, the envelope around them and
    // the requirement half `fieldList` blames a member with are every one of them the
    // framework's or the cross-service renderings' — nothing about this sentence is
    // written here, so a `@pattern` applied by hand cannot be worded differently from one
    // the centralized walk applied.
    let stated: Vec<::aws_smithy_schema_server::Violation> = offences
        .iter()
        .take(::service_common::validation::MAX_VIOLATIONS)
        .map(|offence| ::aws_smithy_schema_server::Violation {
            path: offence.path.clone(),
            kind: ::aws_smithy_schema_server::ViolationKind::Pattern(
                ::service_common::validation::unanchored(offence.pattern),
            ),
            // The request DID carry a value — it is simply not stated, which is what this
            // marks: a clause that reported it as absent would state a different fact.
            value: None,
            sensitive: true,
        })
        .collect();
    let clauses: Vec<String> = stated
        .iter()
        .map(::aws_smithy_schema_server::Violation::message)
        .collect();
    ValidationException {
        message: ::service_common::validation_message::envelope_over(&clauses)
            // Unreachable for the non-empty slice every caller passes, and still the
            // framework's own envelope over the same violations rather than a sentence
            // spelled here.
            .or_else(|| ::aws_smithy_schema_server::envelope(&stated))
            .unwrap_or_default(),
        reason: VALIDATION_REASON_FIELD.to_string(),
        // One blamed field per clause, in the clauses' own order: the members a caller has
        // to fix are the members the sentence named, all of them.
        field_list: Some(
            stated
                .into_iter()
                .map(|violation| ValidationExceptionField {
                    name: violation.path,
                    message: ::service_common::validation_message::requirement(violation.kind),
                })
                .collect(),
        ),
    }
}

/// A stored instant as the `date-time` timestamp `creationTime`/`updateTime` carry.
pub fn wire_timestamp(millis: i64) -> ::aws_smithy_types::DateTime {
    ::aws_smithy_types::DateTime::from_millis(millis)
}

/// Now, in whole milliseconds since the Unix epoch, straight off the system clock.
///
/// The raw reading both store accessors are built on: an operation reads the clock
/// through the store instead —
/// [`ComAmazonawsNotificationscontactsNotificationscontactsState::next_instant_millis`]
/// for the instant it RECORDS, and
/// [`ComAmazonawsNotificationscontactsNotificationscontactsState::current_instant_millis`]
/// for comparing a stored instant against the clock without recording a change of its
/// own — so that every instant this service stamps and compares lies on one timeline.
pub fn now_epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Now, in nanoseconds since the Unix epoch — only an id-generator seed.
fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// SplitMix64: the generator's mixing step, so consecutive seeds do not produce
/// near-identical ids.
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsNotificationscontactsNotificationscontactsState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsNotificationscontactsNotificationscontactsState>)
}
