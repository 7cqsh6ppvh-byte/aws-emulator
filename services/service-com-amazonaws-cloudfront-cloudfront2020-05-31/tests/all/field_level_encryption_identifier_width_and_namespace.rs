// SPDX-License-Identifier: CC0-1.0

//! Whether a value could be an identifier CloudFront ISSUED FOR THE ADDRESSED KIND is what
//! every operation addressed by a field-level encryption identifier reads of it, end to end
//! over HTTP.
//!
//! The rule under test: an operation addressed by a field-level encryption identifier answers
//! the kind's ONE modelled not-found code and its 404 for every identifier it cannot resolve
//! (`smithy_query(query="operation",operation="GetFieldLevelEncryption,GetFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,GetFieldLevelEncryptionProfileConfig")`
//! reports the kind's not-found error and `AccessDenied` and nothing else), so the MESSAGE is
//! all that tells the two conditions apart:
//!
//! * the configuration's `/config` read, the profile's two reads, and the updates and deletes
//!   of both read whether the submitted value could be an identifier CloudFront issued FOR THE
//!   ADDRESSED KIND: a value written in that alphabet (digits and uppercase letters, no
//!   separator and no lower case) under a letter NO kind of this service issues an identifier
//!   under, or under a leading digit, claims no namespace of this mint for a route to read, so
//!   it is carried through to the STORE at ANY width — WHICH identifier of the kind was ever
//!   issued is a property of the store rather than of the value, and the width this service
//!   mints at is one width CloudFront writes an identifier in rather than the only one — and the
//!   record the store holds none under is the record reported ABSENT, as is the addressed kind's
//!   own letter over a body of the issued width. A value written OUTSIDE that alphabet, and one
//!   written in it that CLAIMS a namespace the addressed kind does not own — another kind's
//!   letter, or the kind's own letter at no width an identifier is issued at — could never have
//!   been an identifier of the addressed kind, so the route reports the identifier it cannot
//!   READ ("Id format is invalid") — and so is a value this account really HOLDS a record of
//!   ANOTHER kind under, which NAMES that record;
//! * `GetFieldLevelEncryption`, the configuration's resource read, reads NO form at all: `Id`
//!   is a plain `string` `@httpLabel` with no `@pattern` and no `@length`, so every value
//!   whatever its form is carried through to the store there, and the one the store holds no
//!   configuration under is the configuration reported ABSENT.
//!
//! The rows therefore vary what the rule generalises over:
//!
//! * the BODY at the issued width, written in digits and letters never minted, in zeros, in one
//!   letter, and as the minted identifier with its last character changed — each the record
//!   reported absent, on every route;
//! * the BODY WIDTH, from one character up to three times the width this service issues,
//!   including one short of and one past it — carried through to the store at every width under
//!   a letter no kind of this service issues an identifier under, because the width this service
//!   issues at is one width CloudFront writes an identifier in rather than the only one;
//! * the NAMESPACE LETTER: the addressed kind's own, one no kind of this service issues an
//!   identifier under, the one every other CloudFront entity id is drawn from, and a leading
//!   digit — at the issued width and at every narrower and wider one, because a value claiming a
//!   namespace of this mint names the addressed record only where it is written exactly as that
//!   kind's identifiers are issued;
//! * the identifiers of the NEIGHBOURING kinds this service really minted — the sibling
//!   field-level encryption record's and a public key's — which name those records, so the
//!   routes that read the identifier report the one they cannot read;
//! * the OTHER form CloudFront issues an identifier in, the UUID its key groups and policy
//!   kinds are minted with, at both extremes of its hex alphabet — written outside the
//!   identifier alphabet, so the identifier the route reports it cannot read;
//! * both RESOURCE KINDS of this surface, each through every operation that addresses it by a
//!   path identifier — both readers, the update and the delete;
//! * and the values that are outside the alphabet altogether: a minted identifier in lower
//!   case, the kind's own letter over a lower-cased body, a caller reference, a
//!   hyphenated word and an identifier body carrying a separator — each the identifier the
//!   route reports it cannot read, except on the one route that reads no form at all.
//!
//! The issued width is read off an identifier this emulator really issued, so no width here is
//! written out by hand. The harness, the document builders and the create paths are the
//! crate's own, reused rather than copied — and the harness this suite builds ([`Kind`],
//! [`seed`], [`address`], [`assert_refusal`], [`unresolved_answer`]) is itself reused by
//! `field_level_encryption_identifier_alphabet.rs`,
//! `field_level_encryption_identifier_is_not_refused_on_its_form.rs` and
//! `field_level_encryption_identifier_format_refusal_boundary.rs`, which read the same
//! sentences back through the resources' LIFECYCLE rather than through generated identifiers.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config, get_config_document, simple,
};
use crate::field_level_encryption_profile_lifecycle::{
    create_profile, get_profile, get_profile_config, upload_key, Entity, Profile,
};

/// The sentences CloudFront sends on the wire for these refusals, spelled out here rather than
/// taken from the crate, so a reworded refusal fails this suite.
const NO_SUCH_CONFIG: &str = "The specified field level encryption config does not exist.";
const NO_SUCH_PROFILE: &str = "The specified field level encryption profile does not exist.";

/// The sentence the operations that read the identifier's form answer a value written outside
/// the alphabet CloudFront writes an identifier in, naming the member that carried it.
pub(crate) const UNREADABLE_IDENTIFIER: &str = "Id format is invalid";

/// The caller references the two seeded resources are held under.
pub(crate) const CONFIG_REFERENCE: &str = "fle-id-width-config";
pub(crate) const PROFILE_REFERENCE: &str = "fle-id-width-profile";

/// A namespace letter no kind of this service mints an identifier under, so a value carrying it
/// is in the identifier form without being any other kind's identifier.
const UNMINTED_NAMESPACE: char = 'W';

/// The namespace letters this service issues an identifier under, each the leading character of
/// one resource kind's identifiers: `E` for the family a distribution, a streaming distribution,
/// an origin access identity and an origin access control share, `K` for a public key, `P` for a
/// field-level encryption profile and `C` for a field-level encryption configuration. The suites
/// below read three of them back off identifiers this emulator really issued (the two seeded
/// records and an uploaded public key) rather than taking the list on trust.
pub(crate) const NAMESPACE_LETTERS: [char; 4] = ['E', 'K', 'P', 'C'];

/// Which field-level encryption resource an operation's path identifier names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Config,
    Profile,
}

impl Kind {
    /// The modelled error code every operation addressed by an identifier of this kind answers
    /// an identifier it cannot resolve.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Config => "NoSuchFieldLevelEncryptionConfig",
            Self::Profile => "NoSuchFieldLevelEncryptionProfile",
        }
    }

    /// The sentence this kind answers a value written in the identifier alphabet it holds no
    /// resource for.
    pub(crate) fn absent(self) -> &'static str {
        match self {
            Self::Config => NO_SUCH_CONFIG,
            Self::Profile => NO_SUCH_PROFILE,
        }
    }

    /// The path segment the kind's resources live under, from each operation's `http` binding.
    pub(crate) fn segment(self) -> &'static str {
        match self {
            Self::Config => "field-level-encryption",
            Self::Profile => "field-level-encryption-profile",
        }
    }
}

/// The two resources this emulator really stored, with the documents and version tokens the
/// updates and the deletes below submit, so every refusal is about the identifier rather than
/// about a payload or a precondition.
pub(crate) struct Seeded {
    pub(crate) config_id: String,
    config_etag: String,
    config_document: String,
    pub(crate) profile_id: String,
    profile_etag: String,
    profile_document: String,
}

impl Seeded {
    /// The identifier this emulator minted for `kind` — the row every width below is derived
    /// from.
    pub(crate) fn minted(&self, kind: Kind) -> &str {
        match kind {
            Kind::Config => &self.config_id,
            Kind::Profile => &self.profile_id,
        }
    }

    /// The version token the kind's stored resource is currently at.
    pub(crate) fn etag(&self, kind: Kind) -> &str {
        match kind {
            Kind::Config => &self.config_etag,
            Kind::Profile => &self.profile_etag,
        }
    }

    /// A document the kind's update accepts, so an update is never refused for its payload.
    fn document(&self, kind: Kind) -> &str {
        match kind {
            Kind::Config => &self.config_document,
            Kind::Profile => &self.profile_document,
        }
    }
}

/// Store one profile (encrypting with a freshly uploaded public key) and one configuration
/// naming it.
pub(crate) async fn seed(router: &MultiServiceRouter) -> Seeded {
    let key = upload_key(router, 0).await;
    let profile_document = Profile::new(
        "the seeded profile",
        PROFILE_REFERENCE,
        None,
        vec![Entity::new(&key, "provider-one", &["CreditCard"])],
    )
    .xml();
    let created_profile = create_profile(router, &profile_document).await;
    assert_eq!(
        created_profile.status, 201,
        "case seeding the profile: expected HTTP 201, got {} with {}",
        created_profile.status, created_profile.raw
    );
    let profile_id = created_profile
        .root()
        .text_at("Id")
        .unwrap_or_default()
        .to_string();

    let config_document = simple("the seeded configuration", CONFIG_REFERENCE, &profile_id).xml();
    let created_config = create_config(router, &config_document).await;
    assert_eq!(
        created_config.status, 201,
        "case seeding the configuration: expected HTTP 201, got {} with {}",
        created_config.status, created_config.raw
    );
    let config_id = created_config
        .root()
        .text_at("Id")
        .unwrap_or_default()
        .to_string();

    Seeded {
        config_etag: created_config.header("etag").to_string(),
        config_id,
        config_document,
        profile_etag: created_profile.header("etag").to_string(),
        profile_id,
        profile_document,
    }
}

/// The namespace letter the identifier this emulator really issued for `kind` opens with,
/// checked against the letters this service issues identifiers under so the list this suite
/// reasons with is tied to a real mint.
pub(crate) fn namespace_letter_of(minted: &str) -> char {
    let letter = minted.chars().next().expect("a minted id is not empty");
    assert!(
        NAMESPACE_LETTERS.contains(&letter),
        "case the minted identifier {minted:?}: expected it to open with one of \
         {NAMESPACE_LETTERS:?}, got {letter:?}"
    );
    letter
}

/// Send every operation addressed by an identifier of `kind` at `id`, each answer labelled with
/// the operation's name.
pub(crate) async fn address(
    router: &MultiServiceRouter,
    kind: Kind,
    id: &str,
    seeded: &Seeded,
) -> Vec<(&'static str, Answer)> {
    let segment = kind.segment();
    let etag = seeded.etag(kind);
    let document = seeded.document(kind);
    let (resource_reader, config_reader) = match kind {
        Kind::Config => ("GetFieldLevelEncryption", "GetFieldLevelEncryptionConfig"),
        Kind::Profile => (
            "GetFieldLevelEncryptionProfile",
            "GetFieldLevelEncryptionProfileConfig",
        ),
    };
    let (update, delete) = match kind {
        Kind::Config => (
            "UpdateFieldLevelEncryptionConfig",
            "DeleteFieldLevelEncryptionConfig",
        ),
        Kind::Profile => (
            "UpdateFieldLevelEncryptionProfile",
            "DeleteFieldLevelEncryptionProfile",
        ),
    };

    let resource = match kind {
        Kind::Config => get_config(router, id).await,
        Kind::Profile => get_profile(router, id).await,
    };
    let configuration = match kind {
        Kind::Config => get_config_document(router, id).await,
        Kind::Profile => get_profile_config(router, id).await,
    };
    let updated = call(
        router,
        "PUT",
        &format!("/{API_VERSION}/{segment}/{id}/config"),
        Some(document),
        Some(etag),
    )
    .await;
    let deleted = call(
        router,
        "DELETE",
        &format!("/{API_VERSION}/{segment}/{id}"),
        None,
        Some(etag),
    )
    .await;

    vec![
        (resource_reader, resource),
        (config_reader, configuration),
        (update, updated),
        (delete, deleted),
    ]
}

/// Assert one refusal: its status, its code and — the point of this suite — its message.
pub(crate) fn assert_refusal(answer: &Answer, case: &str, code: &str, message: &str) {
    assert_eq!(
        answer.status, 404,
        "case {case:?}: expected HTTP 404, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        code,
        "case {case:?}: expected code {code}, got {}",
        answer.raw
    );
    let actual = answer.root().find_text("Message").unwrap_or_default();
    assert_eq!(
        actual, message,
        "case {case:?}: expected message {message:?}, got {actual:?}"
    );
}

/// Whether `operation` reads the identifier's FORM at all before it resolves it.
///
/// How much of the form a route reads is that route's own recorded contract: the
/// configuration's RESOURCE read is the one operation of this surface whose recorded answers
/// report the record as ABSENT for a value of any form, so it reads none of it and carries
/// every identifier through to the store; every other operation addressed by one of these
/// identifiers reads the form a value written as an identifier of this mint claims.
pub(crate) fn reads_the_form(operation: &str) -> bool {
    operation != "GetFieldLevelEncryption"
}

/// Whether `value` is written in the characters CloudFront writes an identifier in: digits and
/// uppercase letters, with no separator and no lower case.
pub(crate) fn in_the_identifier_alphabet(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
}

/// Whether `id` could be an identifier CloudFront issued FOR THE KIND `minted` was issued for,
/// as the recorded answers of these routes report it.
///
/// These routes read two things of the value and nothing more. A value written OUTSIDE the
/// alphabet CloudFront writes an identifier in ([`in_the_identifier_alphabet`] — in lower case,
/// around a separator, as a UUID, as a word) claims no identifier of this mint at all. Within
/// that alphabet, a value opening with one of the namespace letters this service issues
/// identifiers under ([`NAMESPACE_LETTERS`]) is written in THAT namespace, so the addressed kind
/// could have answered to it only where it is written exactly as that kind's identifiers are
/// issued — its own letter over a body of the width `minted` carries. Every other value of the
/// alphabet — under a letter no kind issues an identifier under, or under a leading digit, at ANY
/// width — claims no namespace for a route to read, so WHICH identifier was ever issued is a
/// property of the STORE rather than of the value and the record the store holds none under is
/// the record that is ABSENT.
///
/// `minted` is an identifier this emulator really issued for the kind, so the issued WIDTH and
/// the kind's own LETTER are read off the mint rather than written out by hand here.
pub(crate) fn could_be_issued_for_the_kind(id: &str, minted: &str) -> bool {
    if !in_the_identifier_alphabet(id) {
        return false;
    }
    match id.chars().next() {
        Some(letter) if NAMESPACE_LETTERS.contains(&letter) => {
            letter == namespace_letter_of(minted) && id.len() == minted.len()
        }
        _ => true,
    }
}

/// The sentence every operation addressed by an identifier of `kind` answers `id` when the
/// store holds no record under it, where `minted` is an identifier this emulator really issued
/// for that kind.
///
/// The two sentences of the kind's one not-found code: the unreadable identifier for a value that
/// could never be one CloudFront issued for the addressed kind — written outside the alphabet it
/// writes an identifier in, or in that alphabet claiming a namespace of this mint the kind does
/// not own — and the absent record for every value that could be
/// ([`could_be_issued_for_the_kind`]) — as well as for every value
/// whatever its form on the one route that reads no form at all ([`reads_the_form`]).
pub(crate) fn unresolved_answer(
    operation: &str,
    kind: Kind,
    id: &str,
    minted: &str,
) -> &'static str {
    if reads_the_form(operation) && !could_be_issued_for_the_kind(id, minted) {
        UNREADABLE_IDENTIFIER
    } else {
        kind.absent()
    }
}

/// The sentence every operation addressed by an identifier of `kind` answers a value this account
/// really HOLDS a record of ANOTHER kind under.
///
/// Such a value NAMES that record — an identifier CloudFront issued names exactly one — so no
/// record of the addressed kind could ever have answered to it, whatever alphabet and width it is
/// written in, and every route that reads the identifier before resolving it reports the
/// identifier it cannot READ; the one route that reads no form at all ([`reads_the_form`]) still
/// carries it through to the store and reports its own record ABSENT.
pub(crate) fn crossed_answer(operation: &str, kind: Kind) -> &'static str {
    if reads_the_form(operation) {
        UNREADABLE_IDENTIFIER
    } else {
        kind.absent()
    }
}

/// The widths this suite submits a body at that are NOT the width this service issues
/// (`minted`): one character, two, one short of the issued width, one past it, twice it and
/// three times it.
fn other_widths(minted: usize) -> Vec<usize> {
    vec![1, 2, minted - 1, minted + 1, minted * 2, minted * 3]
}

/// A body of `width` characters of the identifier alphabet that no identifier this emulator
/// minted carries: the digits and uppercase letters repeat, so every width is a value of the
/// form without being a value the store ever issued.
fn never_minted_body(width: usize) -> String {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// Every identifier of the kind's own ISSUED FORM this suite submits where an identifier of
/// `kind` belongs: the addressed kind's own namespace letter over a body of the width this
/// service issues, written in several ways none of which the store holds — so each is the
/// record reported absent.
fn identifiers_of_the_issued_form(kind: Kind, seeded: &Seeded) -> Vec<(String, String)> {
    let minted = seeded.minted(kind);
    let namespace = minted.chars().next().unwrap_or(UNMINTED_NAMESPACE);
    let minted_width = minted.len() - 1;

    let mut changed: Vec<char> = minted.chars().collect();
    if let Some(last) = changed.last_mut() {
        *last = if *last == 'A' { 'B' } else { 'A' };
    }
    let changed: String = changed.into_iter().collect();

    let rows = vec![
        (
            "the issued width in digits and letters, never minted".to_string(),
            format!("{namespace}{}", never_minted_body(minted_width)),
        ),
        (
            "the issued width in zeros".to_string(),
            format!("{namespace}{}", "0".repeat(minted_width)),
        ),
        (
            "the issued width in one letter".to_string(),
            format!("{namespace}{}", "Z".repeat(minted_width)),
        ),
        (
            "the minted identifier with its last character changed".to_string(),
            changed,
        ),
    ];
    for (case, id) in &rows {
        assert_ne!(
            id, minted,
            "case {case:?}: the generated identifier must not be the one the store holds"
        );
    }
    rows
}

/// Every value this suite submits where an identifier of `kind` belongs that is written in the
/// identifier alphabet at ANOTHER width or under ANOTHER namespace letter: the kind's own
/// namespace letter at every width in [`other_widths`], a letter no kind of this service issues
/// an identifier under, the letter every other entity id of this service is drawn from and a
/// leading digit — each at the issued width and at every other, so the rows span both halves of
/// what a namespace letter settles.
fn values_of_other_widths_and_namespaces(kind: Kind, seeded: &Seeded) -> Vec<(String, String)> {
    let minted = seeded.minted(kind);
    let namespace = minted.chars().next().unwrap_or(UNMINTED_NAMESPACE);
    let minted_width = minted.len() - 1;

    let mut rows = Vec::new();
    for letter in [namespace, UNMINTED_NAMESPACE, 'E', '0'] {
        let mut submitted = other_widths(minted_width);
        if letter != namespace {
            // At the ISSUED width the leading letter is what says which kind an identifier was
            // issued for, so that width is submitted under every other letter too.
            submitted.push(minted_width);
        }
        for width in submitted {
            let id = format!("{letter}{}", never_minted_body(width));
            assert_ne!(
                id, minted,
                "case the generated identifier {id:?}: it must not be the one the store holds"
            );
            rows.push((
                format!("the namespace letter {letter} with a body of {width} characters"),
                id,
            ));
        }
    }
    rows
}

/// The identifiers of the NEIGHBOURING kinds this emulator really minted, submitted where an
/// identifier of `kind` belongs: each NAMES the record it was issued for, so a route that reads
/// the identifier before resolving it reports it unreadable while the one that reads no form at
/// all resolves it against its own store ([`crossed_answer`]).
fn neighbouring_minted_identifiers(
    kind: Kind,
    seeded: &Seeded,
    public_key: &str,
) -> Vec<(String, String)> {
    let sibling = match kind {
        Kind::Config => seeded.minted(Kind::Profile),
        Kind::Profile => seeded.minted(Kind::Config),
    };
    vec![
        (
            "the sibling field-level encryption kind's minted identifier".to_string(),
            sibling.to_string(),
        ),
        (
            "a public key identifier this service minted".to_string(),
            public_key.to_string(),
        ),
    ]
}

/// Every value this suite submits where an identifier of `kind` belongs that is written outside
/// the identifier alphabet: the minted identifier in lower case, the kind's own letter over a
/// lower-cased body, the resource's caller reference, a hyphenated word and an
/// identifier body carrying a separator.
fn values_outside_the_identifier_alphabet(kind: Kind, seeded: &Seeded) -> Vec<(String, String)> {
    let minted = seeded.minted(kind);
    let reference = match kind {
        Kind::Config => CONFIG_REFERENCE,
        Kind::Profile => PROFILE_REFERENCE,
    };
    let (namespace, body) = minted.split_at(1);

    vec![
        (
            "the minted identifier in lower case".to_string(),
            minted.to_lowercase(),
        ),
        (
            "the kind's own namespace letter over a lower-cased body".to_string(),
            format!("{namespace}{}", body.to_lowercase()),
        ),
        (
            "the resource's caller reference rather than its identifier".to_string(),
            reference.to_string(),
        ),
        ("a hyphenated word".to_string(), "not-an-identifier".to_string()),
        (
            "an identifier body carrying a separator".to_string(),
            format!("{namespace}{}_{}", &body[..1], &body[1..]),
        ),
    ]
}

/// The values this suite submits that are written in the OTHER form CloudFront issues an
/// identifier in — the UUID its key groups, policies and key value stores are minted with.
///
/// That form is written in lower-case hex around separators, so it is outside the alphabet an
/// entity identifier is written in: it claims no namespace of this mint, and the routes that read
/// the alphabet report the identifier they cannot read for it.
fn values_of_the_other_issued_form() -> Vec<(String, String)> {
    vec![
        (
            "a UUID, the namespace the policy kinds are keyed by".to_string(),
            "00000000-0000-0000-0000-000000000000".to_string(),
        ),
        (
            "another UUID, of the hex alphabet's other extreme".to_string(),
            "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        ),
    ]
}

/// An identifier of the kind's own ISSUED FORM that the store holds no record for is the ABSENT
/// record, through every operation addressed by one — whatever body it carries at the width this
/// service issues, since which identifier of that form was ever issued is a property of the
/// store rather than of the value.
#[tokio::test]
async fn an_identifier_of_the_issued_form_the_store_cannot_resolve_reads_as_absent() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        for (case, id) in identifiers_of_the_issued_form(kind, &seeded) {
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({id:?})"),
                    kind.code(),
                    kind.absent(),
                );
            }
        }
    }

    // Every refusal above left both seeded resources where they were.
    assert_eq!(
        get_config(&router, &seeded.config_id).await.status,
        200,
        "case the seeded configuration: expected it to survive every refusal"
    );
    assert_eq!(
        get_profile(&router, &seeded.profile_id).await.status,
        200,
        "case the seeded profile: expected it to survive every refusal"
    );
}

/// The WIDTH decides nothing under a letter no kind of this service issues an identifier under:
/// a body at any width under such a letter, or under a leading digit, is carried through to the
/// store and the record this kind's store holds none under is the record reported ABSENT — while
/// a value that CLAIMS a namespace of this mint the addressed kind does not own (another kind's
/// letter, or the kind's own letter at a width no identifier is issued at) is the identifier the
/// route reports it cannot read, as is a value written in the OTHER form CloudFront issues an
/// identifier in (a UUID, which carries lower case and separators) and the identifier a
/// NEIGHBOURING kind was really minted under, which names that kind's record
/// ([`crossed_answer`]). Every other row is answered by
/// [`unresolved_answer`], through every operation addressed by one.
#[tokio::test]
async fn a_value_of_another_width_or_namespace_is_judged_by_the_form_its_route_reads() {
    let router = emulator();
    let seeded = seed(&router).await;
    let public_key = upload_key(&router, 1).await;

    for kind in [Kind::Config, Kind::Profile] {
        let minted = seeded.minted(kind).to_string();
        let rows = values_of_other_widths_and_namespaces(kind, &seeded)
            .into_iter()
            .chain(values_of_the_other_issued_form());
        for (case, id) in rows {
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({id:?})"),
                    kind.code(),
                    unresolved_answer(operation, kind, &id, &minted),
                );
            }
        }
        for (case, id) in neighbouring_minted_identifiers(kind, &seeded, &public_key) {
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({id:?})"),
                    kind.code(),
                    crossed_answer(operation, kind),
                );
            }
        }
    }

    // Every refusal above left both seeded resources where they were.
    assert_eq!(
        get_config(&router, &seeded.config_id).await.status,
        200,
        "case the seeded configuration: expected it to survive every refusal"
    );
    assert_eq!(
        get_profile(&router, &seeded.profile_id).await.status,
        200,
        "case the seeded profile: expected it to survive every refusal"
    );
}

/// A value OUTSIDE the identifier alphabet — a lower-cased identifier, a UUID, a caller
/// reference, a word — claims no namespace of this service's mint, so every route that reads the
/// alphabet reports the identifier it cannot READ, and the one route that reads no form at all
/// resolves it against the store ([`unresolved_answer`]).
#[tokio::test]
async fn a_value_outside_the_identifier_alphabet_is_resolved_against_the_store() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        let minted = seeded.minted(kind).to_string();
        for (case, id) in values_outside_the_identifier_alphabet(kind, &seeded) {
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({id:?})"),
                    kind.code(),
                    unresolved_answer(operation, kind, &id, &minted),
                );
            }
        }
    }

    // And both seeded resources are still readable at their own identifiers afterwards.
    assert_eq!(
        get_config(&router, &seeded.config_id).await.status,
        200,
        "case the seeded configuration: expected it to survive every refusal"
    );
    assert_eq!(
        get_profile(&router, &seeded.profile_id).await.status,
        200,
        "case the seeded profile: expected it to survive every refusal"
    );
}
