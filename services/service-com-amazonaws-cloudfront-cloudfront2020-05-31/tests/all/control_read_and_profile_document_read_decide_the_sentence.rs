// SPDX-License-Identifier: CC0-1.0

//! Which of the two sentences one not-found code carries on the origin access control's RESOURCE
//! read and on the field-level encryption profile's CONFIGURATION read, end to end over HTTP.
//!
//! The rule under test: an operation addressed by a single resource identifier whose model serves
//! ONE not-found code and no argument error — `GetOriginAccessControl` is
//! `GET /2020-05-31/origin-access-control/{Id}` with `AccessDenied` (403) and
//! `NoSuchOriginAccessControl` (404), `GetFieldLevelEncryptionProfileConfig` is
//! `GET /2020-05-31/field-level-encryption-profile/{Id}/config` with `AccessDenied` (403) and
//! `NoSuchFieldLevelEncryptionProfile` (404), each over an `Id` that is a plain `string`
//! `@httpLabel` carrying no `@pattern` and no `@length`
//! (`smithy_query(query="operation",operation="GetOriginAccessControl,\
//! GetFieldLevelEncryptionProfileConfig")`) — decides the MESSAGE from whether the submitted value
//! could ever have named a resource of the ADDRESSED kind, before it resolves it:
//!
//! * a value that could is carried through to the STORE, which is what records which identifier
//!   was ever issued, and the resource the account holds none of under it is the resource reported
//!   ABSENT;
//! * a value that could NOT — written in no form an identifier of the addressed kind is issued
//!   in, or naming a record this account really holds of another kind of the same mint — is the
//!   identifier the route reports it cannot READ ("Id format is invalid").
//!
//! How much of the value answers that question is each resource kind's own contract, and this
//! suite drives the two routes side by side so neither branch can collapse into the other on
//! either of them:
//!
//! * an origin access control's identifiers come from the namespace its kind SHARES with the
//!   distributions, the streaming distributions and the origin access identities, so within the
//!   identifier ALPHABET neither the letter a value opens with nor the width of its body says
//!   which of those kinds issued it: its read carries every value of that alphabet through to the
//!   store, and only a value written outside the alphabet or one naming another kind's really-held
//!   record is unreadable to it;
//! * a field-level encryption profile's identifiers come from a namespace of its OWN, so its
//!   configuration read reads the NAMESPACE a value of the alphabet claims as well — the profile
//!   kind's own letter over a body of the issued width, or any width under a letter no kind of this
//!   service issues an identifier under, is carried through to the store, while another kind's
//!   letter, and the profile's own letter at a width no identifier is issued at, could never have
//!   been a profile's.
//!
//! The rows span what the rule generalises over, with every letter and every width read off
//! identifiers this emulator really issued rather than written out by hand: the KIND a crossed
//! identifier was really issued for (a distribution, a public key, a field-level encryption
//! configuration, and each of the two addressed kinds, whose own route still SERVES it); the
//! leading character (the shared family's letter, the profile's own letter, a letter no kind
//! issues under, a leading digit); the WIDTH (the issued width, one character short of it, one
//! past it, and wider); and the forms written outside the alphabet (a minted identifier recased, a
//! UUID, a lower-case hyphenated name, a distribution domain name, and a body broken by a
//! separator). Each row states what BOTH routes owe it, so a row where the two kinds read
//! different amounts of the value pins both answers at once.
//!
//! Both sentences are fixed text, so no row may see its own value echoed back. Every refusal here
//! is a reporting call: afterwards each live resource is still served at its own identifier, and
//! the control and the profile are still at the version tokens their creates published.
//!
//! The harness, the create paths and the readers are the crate's own, reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    config, create_distribution, emulator, get_distribution, Answer,
};
use crate::field_level_encryption_config_lifecycle::{create_config, get_config, simple};
// The identifier alphabet and the refusal assertion are the crate's own, published by the suites
// that state them, so no two suites can disagree about either.
use crate::field_level_encryption_identifier_alphabet::body;
use crate::field_level_encryption_identifier_width_and_namespace::assert_refusal;
use crate::field_level_encryption_profile_lifecycle::{
    create_profile, get_profile, get_profile_config, upload_key, Entity, Profile,
};
use crate::origin_access_control_lifecycle::{create_control, get_control, table};
use crate::public_key_lifecycle::get_key;

/// The sentence the origin access control's read answers an identifier of its alphabet the
/// account holds no control under, spelled out here rather than read off the crate under test, so
/// a reworded refusal fails this suite.
const NO_SUCH_CONTROL: &str = "The specified origin access control does not exist.";

/// The sentence the profile's configuration read answers an identifier the profile kind could
/// carry that the account holds no profile under.
const NO_SUCH_PROFILE: &str = "The specified field level encryption profile does not exist.";

/// The sentence either route answers a value that could never have named the resource it
/// addresses.
const UNREADABLE_IDENTIFIER: &str = "Id format is invalid";

/// A namespace letter no kind of this service issues an identifier under, so a value carrying it
/// is of the identifier alphabet without claiming any kind's namespace.
const UNISSUED_NAMESPACE: char = 'W';

/// One of the two routes this suite drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// `GET /2020-05-31/origin-access-control/{Id}`.
    Control,
    /// `GET /2020-05-31/field-level-encryption-profile/{Id}/config`.
    ProfileDocument,
}

/// Both routes, in the order every row below states its two answers in.
const ROUTES: [Route; 2] = [Route::Control, Route::ProfileDocument];

impl Route {
    /// The modelled error code this route answers an `Id` it cannot resolve — the only not-found
    /// code its model serves.
    fn code(self) -> &'static str {
        match self {
            Self::Control => "NoSuchOriginAccessControl",
            Self::ProfileDocument => "NoSuchFieldLevelEncryptionProfile",
        }
    }

    /// Send this route at `id`.
    async fn send(self, router: &MultiServiceRouter, id: &str) -> Answer {
        match self {
            Self::Control => get_control(router, id).await,
            Self::ProfileDocument => get_profile_config(router, id).await,
        }
    }
}

/// The identifiers this emulator really minted, each through the kind's own create, and the
/// version tokens the two addressed kinds published.
struct Live {
    control: String,
    control_etag: String,
    profile: String,
    profile_etag: String,
    distribution: String,
    public_key: String,
    config: String,
}

/// One row: what it is a case of, the value submitted where an identifier belongs, and what each
/// route owes it — a sentence, or [`None`] where that route SERVES the value because it names its
/// own live resource. Spelled out rather than computed, so a change of either kind's contract in
/// either direction fails this suite.
struct Row {
    case: String,
    id: String,
    on_control: Option<&'static str>,
    on_profile_document: Option<&'static str>,
}

impl Row {
    /// What `route` owes this row.
    fn expected(&self, route: Route) -> Option<&'static str> {
        match route {
            Route::Control => self.on_control,
            Route::ProfileDocument => self.on_profile_document,
        }
    }
}

/// Create one origin access control, one field-level encryption profile (over an uploaded public
/// key), one field-level encryption configuration naming that profile and one distribution, each
/// through its own API, and report the identifiers and version tokens they handed back.
async fn live(router: &MultiServiceRouter) -> Live {
    let created_control = create_control(
        router,
        &table()[0]
            .with_name("the control these rows address", "control-and-profile-read")
            .xml(),
    )
    .await;
    assert_eq!(
        created_control.status, 201,
        "case creating the control: expected HTTP 201, got {} with {}",
        created_control.status, created_control.raw
    );

    let public_key = upload_key(router, 0).await;
    let created_profile = create_profile(
        router,
        &Profile::new(
            "the profile these rows address",
            "profile-and-control-read",
            None,
            vec![Entity::new(&public_key, "provider-one", &["CreditCard"])],
        )
        .xml(),
    )
    .await;
    assert_eq!(
        created_profile.status, 201,
        "case creating the profile: expected HTTP 201, got {} with {}",
        created_profile.status, created_profile.raw
    );
    let profile = created_profile
        .root()
        .text_at("Id")
        .unwrap_or_default()
        .to_string();

    let created_config = create_config(
        router,
        &simple(
            "the configuration these rows cross",
            "config-crossed-onto-the-reads",
            &profile,
        )
        .xml(),
    )
    .await;
    assert_eq!(
        created_config.status, 201,
        "case creating the configuration: expected HTTP 201, got {} with {}",
        created_config.status, created_config.raw
    );

    let created_distribution = create_distribution(
        router,
        &config(
            "the distribution these rows cross",
            "distribution-crossed-onto-the-reads",
        )
        .xml(),
    )
    .await;
    assert_eq!(
        created_distribution.status, 201,
        "case creating the distribution: expected HTTP 201, got {} with {}",
        created_distribution.status, created_distribution.raw
    );

    let live = Live {
        control: created_control
            .root()
            .text_at("Id")
            .unwrap_or_default()
            .to_string(),
        control_etag: created_control.header("etag").to_string(),
        profile_etag: created_profile.header("etag").to_string(),
        profile,
        distribution: created_distribution
            .root()
            .text_at("Id")
            .unwrap_or_default()
            .to_string(),
        public_key,
        config: created_config
            .root()
            .text_at("Id")
            .unwrap_or_default()
            .to_string(),
    };

    // Every identifier the rows reason about is one this service really issued, at one width, and
    // the two addressed kinds published a version token for the round trip at the end.
    for (case, id) in [
        ("the origin access control", &live.control),
        ("the field-level encryption profile", &live.profile),
        ("the distribution", &live.distribution),
        ("the public key", &live.public_key),
        ("the field-level encryption configuration", &live.config),
    ] {
        assert_eq!(
            id.len(),
            live.control.len(),
            "case {case}: expected an identifier of the width the control's is issued at ({}), \
             got {id:?}",
            live.control.len()
        );
    }
    for (case, token) in [
        ("the control", &live.control_etag),
        ("the profile", &live.profile_etag),
    ] {
        assert!(
            !token.is_empty(),
            "case creating {case}: expected a version token in the ETag header, got {token:?}"
        );
    }
    // The two addressed kinds are issued under DIFFERENT namespace letters, which is what makes
    // the rows below read differently on the two routes.
    assert_ne!(
        live.control.chars().next(),
        live.profile.chars().next(),
        "case the minted identifiers: expected the control ({:?}) and the profile ({:?}) to carry \
         different namespace letters",
        live.control,
        live.profile
    );
    live
}

/// The values this suite submits where an identifier of each addressed kind belongs.
fn rows(live: &Live) -> Vec<Row> {
    let shared = live
        .control
        .chars()
        .next()
        .expect("the control's minted identifier");
    let profile_letter = live
        .profile
        .chars()
        .next()
        .expect("the profile's minted identifier");
    let issued = live.control.len();

    let rows = vec![
        // The CROSSOVER: an identifier this account really holds another kind's record under
        // names that record, so neither addressed kind could ever have answered to it.
        Row {
            case: "a live distribution's identifier".to_string(),
            id: live.distribution.clone(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a live public key's identifier".to_string(),
            id: live.public_key.clone(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a live field-level encryption configuration's identifier".to_string(),
            id: live.config.clone(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        // Each addressed kind's OWN live identifier is served by its own route and crossed on the
        // other's.
        Row {
            case: "a live origin access control's identifier".to_string(),
            id: live.control.clone(),
            on_control: None,
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a live field-level encryption profile's identifier".to_string(),
            id: live.profile.clone(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: None,
        },
        // Within the ALPHABET, holding no record: the shared family carries every one of these
        // through to its store, while the profile's configuration read carries only the ones
        // claiming no namespace of this mint other than the profile's own, at its issued width.
        Row {
            case: "the shared namespace letter over a body never minted, at the issued width"
                .to_string(),
            id: format!("{shared}{}", body(issued - 1)),
            on_control: Some(NO_SUCH_CONTROL),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "the shared namespace letter, one character short of the issued width"
                .to_string(),
            id: format!("{shared}{}", body(issued - 2)),
            on_control: Some(NO_SUCH_CONTROL),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "the profile's namespace letter over a body never minted, at the issued width"
                .to_string(),
            id: format!("{profile_letter}{}", body(issued - 1)),
            on_control: Some(NO_SUCH_CONTROL),
            on_profile_document: Some(NO_SUCH_PROFILE),
        },
        Row {
            case: "the profile's namespace letter, one character past the issued width".to_string(),
            id: format!("{profile_letter}{}", body(issued)),
            on_control: Some(NO_SUCH_CONTROL),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a letter no kind of this service issues an identifier under, at the issued \
                   width"
                .to_string(),
            id: format!("{UNISSUED_NAMESPACE}{}", body(issued - 1)),
            on_control: Some(NO_SUCH_CONTROL),
            on_profile_document: Some(NO_SUCH_PROFILE),
        },
        Row {
            case: "the same letter, wider than any identifier is issued at".to_string(),
            id: format!("{UNISSUED_NAMESPACE}{}", body(issued + 4)),
            on_control: Some(NO_SUCH_CONTROL),
            on_profile_document: Some(NO_SUCH_PROFILE),
        },
        Row {
            case: "a leading digit at the issued width".to_string(),
            id: format!("7{}", body(issued - 1)),
            on_control: Some(NO_SUCH_CONTROL),
            on_profile_document: Some(NO_SUCH_PROFILE),
        },
        // Written OUTSIDE the alphabet CloudFront writes an identifier in: each was never an
        // identifier of this service, so both routes report the identifier they cannot read.
        Row {
            case: "a live origin access control's identifier in lower case".to_string(),
            id: live.control.to_lowercase(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a UUID, the other form CloudFront issues an identifier in".to_string(),
            id: "3f2504e0-4f89-41d3-9a0c-0305e82c3301".to_string(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a lower-case hyphenated name of no identifier form".to_string(),
            id: "nonexistent-resource-id-000".to_string(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a distribution domain name rather than an identifier".to_string(),
            id: "d111111abcdef8.cloudfront.net".to_string(),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
        Row {
            case: "a body of the issued width broken by a separator".to_string(),
            id: format!("{shared}{}-A", body(issued - 3)),
            on_control: Some(UNREADABLE_IDENTIFIER),
            on_profile_document: Some(UNREADABLE_IDENTIFIER),
        },
    ];

    // No row the rule expects to be unresolved may be a value this account really holds a record
    // of the ADDRESSED kind under: the two rows that are, are the two served above.
    for row in &rows {
        for (route, held) in [
            (Route::Control, &live.control),
            (Route::ProfileDocument, &live.profile),
        ] {
            if row.expected(route).is_some() {
                assert_ne!(
                    &row.id, held,
                    "case {:?}: {route:?} holds a record under the submitted value, so it cannot \
                     be a row that is refused",
                    row.case
                );
            }
        }
    }
    rows
}

/// RULE: the origin access control's resource read and the field-level encryption profile's
/// configuration read each answer their kind's one not-found code and its 404 for an `Id` they
/// cannot resolve, and the sentence follows whether the submitted value could ever have named a
/// resource of the ADDRESSED kind — read from the value and from the records this account really
/// holds, before the addressed resource is resolved.
#[tokio::test]
async fn an_unresolved_identifier_is_worded_by_what_the_addressed_kind_could_carry() {
    let router = emulator();
    let live = live(&router).await;

    for row in rows(&live) {
        for route in ROUTES {
            let case = format!("{route:?} with {} ({:?})", row.case, row.id);
            let answer = route.send(&router, &row.id).await;
            match row.expected(route) {
                Some(message) => {
                    assert_refusal(&answer, &case, route.code(), message);
                    // Both sentences are fixed text: nothing the request submitted reaches the
                    // wire. Read only of a value long enough for its presence to mean something,
                    // since a single character of the alphabet occurs in the envelope's own
                    // element names.
                    if row.id.len() >= 8 {
                        assert!(
                            !answer.raw.contains(row.id.as_str()),
                            "case {case}: the refusal echoed {:?} back in {}",
                            row.id,
                            answer.raw
                        );
                    }
                }
                None => {
                    assert_eq!(
                        answer.status, 200,
                        "case {case}: expected the route to serve its own resource with HTTP 200, \
                         got {} with {}",
                        answer.status, answer.raw
                    );
                    // And to serve it at the version token its create published, so a served row
                    // is the resource this account really holds rather than any 200.
                    let token = match route {
                        Route::Control => &live.control_etag,
                        Route::ProfileDocument => &live.profile_etag,
                    };
                    assert_eq!(
                        answer.header("etag"),
                        token.as_str(),
                        "case {case}: expected the version token {token:?}, got {:?}",
                        answer.header("etag")
                    );
                }
            }
        }
    }

    // None of those calls changed what a later caller sees: every live resource is still served at
    // its own identifier, and the two addressed kinds are still at the version tokens their
    // creates published.
    for (case, answer, token) in [
        (
            "the origin access control",
            get_control(&router, &live.control).await,
            Some(&live.control_etag),
        ),
        (
            "the profile's configuration",
            get_profile_config(&router, &live.profile).await,
            Some(&live.profile_etag),
        ),
        (
            "the profile",
            get_profile(&router, &live.profile).await,
            Some(&live.profile_etag),
        ),
        (
            "the distribution",
            get_distribution(&router, &live.distribution).await,
            None,
        ),
        ("the public key", get_key(&router, &live.public_key).await, None),
        (
            "the field-level encryption configuration",
            get_config(&router, &live.config).await,
            None,
        ),
    ] {
        assert_eq!(
            answer.status, 200,
            "case {case} after every refusal: expected HTTP 200, got {} with {}",
            answer.status, answer.raw
        );
        if let Some(token) = token {
            assert_eq!(
                answer.header("etag"),
                token.as_str(),
                "case {case} after every refusal: expected the version token {token:?}, got {:?}",
                answer.header("etag")
            );
        }
    }
}
