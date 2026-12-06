// SPDX-License-Identifier: CC0-1.0

//! An identifier this account really HOLDS a record of one kind under, submitted where another
//! kind's belongs, end to end over HTTP.
//!
//! The rule under test: an identifier CloudFront issued names exactly ONE record, so a value this
//! account really holds a record of ANOTHER kind under could never have named the resource a
//! route is addressed by — and a route whose own recorded contract READS the identifier before it
//! resolves it reports the identifier it cannot READ ("Id format is invalid") rather than its own
//! resource as ABSENT, while a route that reads nothing of the value reports its resource absent
//! for that value as for any other. Both sentences travel under the route's one
//! modelled not-found code and its 404
//! (`smithy_query(query="operation",operation="GetPublicKey,GetFieldLevelEncryptionProfile,GetFieldLevelEncryptionProfileConfig,GetFieldLevelEncryptionConfig,GetOriginAccessControl,GetDistribution")`
//! reports each kind's not-found error and `AccessDenied` and no argument error, over an `Id`
//! that is a plain `string` `@httpLabel` with no `@pattern` and no `@length`), so the MESSAGE is
//! the whole of what tells the two conditions apart.
//!
//! The boundary the rule draws is the RECORD on the routes whose kind's identifiers come from
//! the namespace the submitted value's letter marks: a value of the very same alphabet,
//! width and namespace letter that the account holds NO record under is carried through to the
//! store there, and the resource it holds none of is reported ABSENT. One character tells the two
//! rows apart on those routes.
//!
//! The rows span what the rule generalises over:
//!
//! * the KIND the submitted identifier was really issued for: a public key, a field-level
//!   encryption profile, a field-level encryption configuration, an origin access control and a
//!   distribution — each created through its OWN API in this account and each confirmed live
//!   through its own reader first, so every crossed value is a working identifier of another kind
//!   rather than a value made up to look like one;
//! * the ROUTE addressed: both of the profile's reads, the configuration's DOCUMENT read and the
//!   origin access control's read — each of which reads the identifier before resolving it —
//!   beside the three whose own recorded answers read no such claim: the public key's read, which
//!   resolves every `Id` against the store, the configuration's RESOURCE read
//!   (`GetFieldLevelEncryption`), which carries every value through to the store, and the
//!   distribution's read, whose kind shares its namespace letter with three others so only the
//!   store can answer for a value of that alphabet;
//! * HELD against NOT HELD: beside every crossed identifier, the same identifier with its last
//!   character changed — the same alphabet, the same width, the same namespace letter, and no
//!   record of any kind under it — which the origin access control's and the distribution's
//!   routes report as the resource that is ABSENT, their kind's identifiers coming from the
//!   namespace that letter marks, as do the configuration's resource read and the public key's
//!   read, which read no form at all; the field-level encryption records' routes read the value's
//!   namespace CLAIM instead, which marks a namespace their own identifiers never come from.
//!
//! Every one of these is a reporting call, so the control afterwards reads each of the five
//! records back at its own identifier: none of the refusals above may change what a later caller
//! sees.
//!
//! The create paths, the document builders and the wire harness are the crate's own, reused
//! rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    config, create_distribution, emulator, get_distribution, Answer,
};
use crate::field_level_encryption_config_lifecycle::{
    create_config, get_config, get_config_document, simple,
};
use crate::field_level_encryption_profile_lifecycle::{
    create_profile, get_profile, get_profile_config, upload_key, Entity, Profile,
};
use crate::origin_access_control_lifecycle::{create_control, get_control, table};
use crate::public_key_lifecycle::get_key;

/// The sentence a route answers an identifier it cannot READ, spelled out here rather than taken
/// from the crate under test, so a reworded refusal fails this suite.
const UNREADABLE_IDENTIFIER: &str = "Id format is invalid";

/// The sentence each kind's one not-found code carries for an identifier the store holds no
/// record under — the OTHER condition that code covers.
const NO_SUCH_PUBLIC_KEY: &str = "The specified CloudFront public key does not exist.";
const NO_SUCH_PROFILE: &str = "The specified field level encryption profile does not exist.";
const NO_SUCH_CONFIG: &str = "The specified field level encryption config does not exist.";
const NO_SUCH_CONTROL: &str = "The specified origin access control does not exist.";
const NO_SUCH_DISTRIBUTION: &str = "The specified distribution does not exist.";

/// One kind of this service whose identifiers are drawn from one mint — a namespace letter over a
/// body of the identifier alphabet — so that an identifier of any of them can be submitted where
/// another's belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    PublicKey,
    Profile,
    Config,
    Control,
    Distribution,
}

/// Every kind this suite holds a record of.
const KINDS: [Kind; 5] = [
    Kind::PublicKey,
    Kind::Profile,
    Kind::Config,
    Kind::Control,
    Kind::Distribution,
];

/// One route addressed by a resource identifier: the kind it addresses, and how it reads a value
/// before resolving it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// `GET /2020-05-31/public-key/{Id}`.
    PublicKey,
    /// `GET /2020-05-31/field-level-encryption-profile/{Id}`.
    Profile,
    /// `GET /2020-05-31/field-level-encryption-profile/{Id}/config`.
    ProfileDocument,
    /// `GET /2020-05-31/field-level-encryption/{Id}/config`.
    ConfigDocument,
    /// `GET /2020-05-31/field-level-encryption/{Id}` — the configuration's RESOURCE read, whose
    /// recorded answers read no form and no record of the value at all.
    ConfigResource,
    /// `GET /2020-05-31/origin-access-control/{Id}`.
    Control,
    /// `GET /2020-05-31/distribution/{Id}` — the contrast: this kind SHARES its namespace letter
    /// with the streaming distributions, the origin access identities and the origin access
    /// controls, so its routes read the identifier ALPHABET and leave the rest to the store.
    Distribution,
}

/// Every route this suite drives.
const ROUTES: [Route; 7] = [
    Route::PublicKey,
    Route::Profile,
    Route::ProfileDocument,
    Route::ConfigDocument,
    Route::ConfigResource,
    Route::Control,
    Route::Distribution,
];

impl Route {
    /// The kind this route addresses, whose own identifier it serves.
    fn kind(self) -> Kind {
        match self {
            Self::PublicKey => Kind::PublicKey,
            Self::Profile | Self::ProfileDocument => Kind::Profile,
            Self::ConfigDocument | Self::ConfigResource => Kind::Config,
            Self::Control => Kind::Control,
            Self::Distribution => Kind::Distribution,
        }
    }

    /// The modelled error code this route answers an identifier it cannot resolve (HTTP 404).
    fn code(self) -> &'static str {
        match self.kind() {
            Kind::PublicKey => "NoSuchPublicKey",
            Kind::Profile => "NoSuchFieldLevelEncryptionProfile",
            Kind::Config => "NoSuchFieldLevelEncryptionConfig",
            Kind::Control => "NoSuchOriginAccessControl",
            Kind::Distribution => "NoSuchDistribution",
        }
    }

    /// The sentence that code carries for an identifier the store holds no record under.
    fn absent(self) -> &'static str {
        match self.kind() {
            Kind::PublicKey => NO_SUCH_PUBLIC_KEY,
            Kind::Profile => NO_SUCH_PROFILE,
            Kind::Config => NO_SUCH_CONFIG,
            Kind::Control => NO_SUCH_CONTROL,
            Kind::Distribution => NO_SUCH_DISTRIBUTION,
        }
    }

    /// The sentence this route owes an identifier this account really holds ANOTHER kind's record
    /// under.
    ///
    /// Such a value NAMES that record, so no resource of the addressed kind could ever have
    /// answered to it — which is what the routes that read the identifier before resolving it
    /// report. The three exceptions are each their own route's recorded contract: the public
    /// key's routes read nothing of the value and resolve every `Id` against the store, the
    /// configuration's RESOURCE read carries every value through to the store, and the
    /// distribution's read resolves every value of the identifier alphabet against it.
    fn crossed(self) -> &'static str {
        match self {
            Self::PublicKey | Self::ConfigResource | Self::Distribution => self.absent(),
            _ => UNREADABLE_IDENTIFIER,
        }
    }

    /// The sentence this route owes a value of the SAME shape as another kind's identifier that
    /// this account holds NO record under.
    ///
    /// Every value here carries ANOTHER kind's namespace letter at the width an identifier is
    /// issued at, so what each route answers is its own recorded contract. The origin access
    /// control's and the distribution's routes resolve such a value against their own store and
    /// report their resource ABSENT, because their kind's identifiers come from the namespace
    /// that letter marks and WHICH identifier of it was ever issued is a property of the store;
    /// the configuration's RESOURCE read reads no form at all and reports its record absent too,
    /// as do the public key's routes, which read nothing of the value either. The field-level
    /// encryption records' routes read the value's claim instead — the letter marks a namespace
    /// their own identifiers never come from — so the value is unreadable to them whether or not
    /// a record answers to it.
    fn unheld(self) -> &'static str {
        match self {
            Self::Profile | Self::ProfileDocument | Self::ConfigDocument => UNREADABLE_IDENTIFIER,
            _ => self.absent(),
        }
    }

    /// Send this route at `id`.
    async fn send(self, router: &MultiServiceRouter, id: &str) -> Answer {
        match self {
            Self::PublicKey => get_key(router, id).await,
            Self::Profile => get_profile(router, id).await,
            Self::ProfileDocument => get_profile_config(router, id).await,
            Self::ConfigDocument => get_config_document(router, id).await,
            Self::ConfigResource => get_config(router, id).await,
            Self::Control => get_control(router, id).await,
            Self::Distribution => get_distribution(router, id).await,
        }
    }
}

/// The identifier this account really holds for each kind, each minted by that kind's own create.
struct Held {
    public_key: String,
    profile: String,
    config: String,
    control: String,
    distribution: String,
}

impl Held {
    /// The identifier of `kind` this account holds.
    fn minted(&self, kind: Kind) -> &str {
        match kind {
            Kind::PublicKey => &self.public_key,
            Kind::Profile => &self.profile,
            Kind::Config => &self.config,
            Kind::Control => &self.control,
            Kind::Distribution => &self.distribution,
        }
    }
}

/// Assert a create answered 201 and report the identifier it handed back.
fn minted(answer: &Answer, case: &str) -> String {
    assert_eq!(
        answer.status, 201,
        "case creating {case}: expected HTTP 201, got {} with {}",
        answer.status, answer.raw
    );
    let id = answer.root().text_at("Id").unwrap_or_default().to_string();
    assert!(
        !id.is_empty(),
        "case creating {case}: expected a minted identifier, got {}",
        answer.raw
    );
    id
}

/// Create one record of every kind through its OWN API, and report the identifier each create
/// handed back.
async fn hold(router: &MultiServiceRouter) -> Held {
    let encrypting_key = upload_key(router, 0).await;
    let profile_id = minted(
        &create_profile(
            router,
            &Profile::new(
                "the profile these rows cross",
                "crossed-record-profile",
                None,
                vec![Entity::new(&encrypting_key, "provider-one", &["CreditCard"])],
            )
            .xml(),
        )
        .await,
        "the profile",
    );
    let config_id = minted(
        &create_config(
            router,
            &simple(
                "the configuration these rows cross",
                "crossed-record-config",
                &profile_id,
            )
            .xml(),
        )
        .await,
        "the configuration",
    );
    let control_id = minted(
        &create_control(
            router,
            &table()[0]
                .with_name("the control these rows cross", "crossed-record-oac")
                .xml(),
        )
        .await,
        "the control",
    );
    let distribution_id = minted(
        &create_distribution(
            router,
            &config(
                "the distribution these rows cross",
                "crossed-record-distribution",
            )
            .xml(),
        )
        .await,
        "the distribution",
    );

    Held {
        public_key: encrypting_key,
        profile: profile_id,
        config: config_id,
        control: control_id,
        distribution: distribution_id,
    }
}

/// The same identifier with its last character changed: the same alphabet, the same width and the
/// same namespace letter, and no record of any kind under it.
fn never_minted(id: &str) -> String {
    let mut changed: Vec<char> = id.chars().collect();
    if let Some(last) = changed.last_mut() {
        *last = if *last == 'A' { 'B' } else { 'A' };
    }
    changed.into_iter().collect()
}

/// Assert one refusal: its status, its code and — the point of this suite — its message, which
/// must carry nothing the request submitted.
fn assert_refusal(answer: &Answer, case: &str, code: &str, message: &str, id: &str) {
    assert_eq!(
        answer.status, 404,
        "case {case}: expected HTTP 404, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        code,
        "case {case}: expected code {code}, got {}",
        answer.raw
    );
    let actual = answer.root().find_text("Message").unwrap_or_default();
    assert_eq!(
        actual, message,
        "case {case}: expected the sentence {message:?}, got {actual:?}"
    );
    assert!(
        !answer.raw.contains(id),
        "case {case}: the refusal echoed {id:?} back in {}",
        answer.raw
    );
}

/// RULE: a route addressed by a resource identifier reports the identifier it cannot read for a
/// value this account really holds ANOTHER kind's record under, and its own resource as absent for
/// a value of the same shape the account holds no record under at all.
#[tokio::test]
async fn an_identifier_naming_another_kinds_record_is_refused_as_unreadable() {
    let router = emulator();
    let held = hold(&router).await;

    // The positive control the rule needs: every crossed value is an identifier this account
    // really resolves for its OWN kind.
    for kind in KINDS {
        let route = match kind {
            Kind::PublicKey => Route::PublicKey,
            Kind::Profile => Route::Profile,
            Kind::Config => Route::ConfigResource,
            Kind::Control => Route::Control,
            Kind::Distribution => Route::Distribution,
        };
        let answer = route.send(&router, held.minted(kind)).await;
        assert_eq!(
            answer.status, 200,
            "case {kind:?} at its own identifier ({:?}): expected HTTP 200, got {} with {}",
            held.minted(kind),
            answer.status,
            answer.raw
        );
    }

    for route in ROUTES {
        for kind in KINDS.into_iter().filter(|kind| *kind != route.kind()) {
            let crossed = held.minted(kind).to_string();
            let answer = route.send(&router, &crossed).await;
            assert_refusal(
                &answer,
                &format!("{route:?} with the {kind:?} this account holds ({crossed:?})"),
                route.code(),
                route.crossed(),
                &crossed,
            );

            // The boundary: the same shape, one character apart, under no record at all.
            let unheld = never_minted(&crossed);
            let answer = route.send(&router, &unheld).await;
            assert_refusal(
                &answer,
                &format!(
                    "{route:?} with a {kind:?}-shaped identifier this account holds no record \
                     under ({unheld:?})"
                ),
                route.code(),
                route.unheld(),
                &unheld,
            );
        }
    }

    // None of those reporting calls changed what a later caller sees: every record is still served
    // at the identifier its own create handed back.
    for (case, answer) in [
        ("the public key", get_key(&router, &held.public_key).await),
        ("the profile", get_profile(&router, &held.profile).await),
        (
            "the profile document",
            get_profile_config(&router, &held.profile).await,
        ),
        ("the configuration", get_config(&router, &held.config).await),
        (
            "the configuration document",
            get_config_document(&router, &held.config).await,
        ),
        ("the control", get_control(&router, &held.control).await),
        (
            "the distribution",
            get_distribution(&router, &held.distribution).await,
        ),
    ] {
        assert_eq!(
            answer.status, 200,
            "case {case}: expected it to survive every refusal, got {} with {}",
            answer.status, answer.raw
        );
    }
}
