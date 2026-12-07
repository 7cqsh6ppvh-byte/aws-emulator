// SPDX-License-Identifier: CC0-1.0

//! Which of the two sentences `NoSuchOriginAccessControl` carries an `Id` the service cannot
//! resolve, end to end over HTTP.
//!
//! The rule under test: HOW MUCH of a submitted `Id` an operation reads before it resolves it
//! against the store is that ROUTE's own contract
//! (`smithy_query(query="operation",operation="GetOriginAccessControlConfig,GetOriginAccessControl,UpdateOriginAccessControl,DeleteOriginAccessControl")`
//! reports `Id` as a required `@httpLabel` on a plain `string` — no `@pattern`, no `@length` —
//! and `NoSuchOriginAccessControl` (HTTP 404) as the only error covering an `Id` it cannot
//! resolve, so one code covers two conditions and the MESSAGE tells them apart, and nothing in
//! the model makes a form refusal available anywhere). The CONFIGURATION DOCUMENT read reads
//! NOTHING of the way the value is written: it carries every `Id` through to the STORE and
//! reports the control that is ABSENT, "The specified origin access control does not exist.",
//! whatever alphabet, width, namespace letter or body the value carries and whatever record of
//! another kind it names. The routes addressed by the CONTROL itself read two things before the
//! store, and report the identifier they cannot READ, "Id format is invalid", for a value
//! written outside the alphabet CloudFront writes an entity identifier in and for one this
//! account really holds a record of ANOTHER kind of the same mint under. Both sentences are
//! fixed text in full — nothing of the request or of the store is interpolated into either.
//!
//! The rows span what the rule generalises over. The FORM of a value that no record answers to:
//! an identifier of the shared mint at the width this
//! service issues one at that was never
//! minted, one far wider and one a single character, the identifier of a control a delete
//! retired, a hyphenated lower-case token of the shape a caller invents, a minted identifier in
//! lower case and in mixed case, a UUID, an
//! underscored token, a bare word, a domain name and a control's own name, beside the
//! really-held records — a distribution and an origin access identity, two
//! kinds of the namespace an origin access control shares, and a public key, a kind minted under
//! a namespace letter of its own.
//!
//! Every row is driven through `GetOriginAccessControlConfig` — the route this rule was filed on
//! — and through the control's own read beside it, so the per-route split stays decidable, and
//! one row of each side is driven through all four routes addressed by that `Id`. The control
//! this account holds is read back through
//! `GetOriginAccessControlConfig` afterwards, reporting the configuration its create submitted:
//! these are reporting calls and refused mutations, so none of them may change what a later
//! caller sees.
//!
//! The wire harness, the configuration table and the create helpers are the crate's own.

use smithy_server_runtime::MultiServiceRouter;

use crate::announced_location_uri::origin_access_identity_xml;
use crate::distribution_lifecycle::{
    call, config, create_distribution, emulator, Answer, API_VERSION,
};
use crate::origin_access_control_lifecycle::{create_control, get_control, table, Control};
use crate::public_key_lifecycle::{create_key, pem, Key};

/// The sentence these routes state "the account holds no control under this id" in, written out
/// here rather than read off the crate under test: the WORDING is what this suite holds them to.
const NO_SUCH_CONTROL: &str = "The specified origin access control does not exist.";

/// The sentence they state "no control could EVER have answered to this id" in, written out here
/// for the same reason — the answer of the routes that read the submitted value's form.
const UNREADABLE_IDENTIFIER: &str = "Id format is invalid";

/// The code every one of these routes answers an `Id` it cannot resolve under.
const NO_SUCH_CONTROL_CODE: &str = "NoSuchOriginAccessControl";

/// The `Name` the control this suite reads back was created with, and the caller reference its
/// create was made under.
const LIVE_CONTROL_NAME: &str = "oac-store-resolved";

/// One route addressed by an origin access control `Id`.
#[derive(Debug, Clone, Copy)]
enum Route {
    /// `GET /2020-05-31/origin-access-control/{Id}/config` — the route the rule was filed on.
    GetConfig,
    /// `GET /2020-05-31/origin-access-control/{Id}`.
    Get,
    /// `PUT /2020-05-31/origin-access-control/{Id}/config`.
    Update,
    /// `DELETE /2020-05-31/origin-access-control/{Id}`.
    Delete,
}

/// Every route the model addresses an origin access control by its `Id` on.
const ROUTES: [Route; 4] = [Route::GetConfig, Route::Get, Route::Update, Route::Delete];

impl Route {
    /// The sentence this route owes a value no control could EVER have answered to — one written
    /// outside the identifier alphabet, or one naming a record this account really holds of
    /// another kind. The routes addressed by the CONTROL read both before the store and report
    /// the identifier they cannot READ; the configuration document read reads neither, so the
    /// store alone decides there and every such value is the control reported ABSENT.
    fn cannot_read(self) -> &'static str {
        match self {
            Self::GetConfig => NO_SUCH_CONTROL,
            _ => UNREADABLE_IDENTIFIER,
        }
    }

    /// Send this route at `id`, carrying the live control's current version token so no
    /// conditional route is refused for a precondition, and a configuration the update accepts
    /// so it is never refused for its payload.
    async fn send(
        self,
        router: &MultiServiceRouter,
        id: &str,
        document: &str,
        version: &str,
    ) -> Answer {
        match self {
            Self::GetConfig => read_config(router, id).await,
            Self::Get => get_control(router, id).await,
            Self::Update => {
                call(
                    router,
                    "PUT",
                    &format!("/{API_VERSION}/origin-access-control/{id}/config"),
                    Some(document),
                    Some(version),
                )
                .await
            }
            Self::Delete => {
                call(
                    router,
                    "DELETE",
                    &format!("/{API_VERSION}/origin-access-control/{id}"),
                    None,
                    Some(version),
                )
                .await
            }
        }
    }
}

/// `GET /2020-05-31/origin-access-control/{Id}/config` — the operation's own `http` binding.
async fn read_config(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/origin-access-control/{id}/config"),
        None,
        None,
    )
    .await
}

/// What this account really holds: the one control these rows address, and the records of three
/// OTHER kinds whose identifiers the rows submit in its place.
struct Held {
    control: Control,
    control_id: String,
    control_document: String,
    control_etag: String,
    distribution_id: String,
    origin_access_identity_id: String,
    public_key_id: String,
    /// The identifier of a control this account created and then deleted.
    retired_control_id: String,
}

/// Create one origin access control, one distribution, one origin access identity and one
/// public key through their own APIs, plus a second control a delete retires, and report the
/// identifier each create handed back.
async fn held(router: &MultiServiceRouter) -> Held {
    let control = table()[0].with_name("the control these rows address", LIVE_CONTROL_NAME);
    let control_document = control.xml();
    let created = create_control(router, &control_document).await;
    assert_eq!(
        created.status, 201,
        "case creating the control: expected HTTP 201, got {} with {}",
        created.status, created.raw
    );
    let control_id = created.root().text_at("Id").unwrap_or_default().to_string();
    let control_etag = created.header("etag").to_string();

    let retired_document = table()[1]
        .with_name("a control this suite retires", "oac-store-resolved-retired")
        .xml();
    let retired = create_control(router, &retired_document).await;
    assert_eq!(
        retired.status, 201,
        "case creating the control to retire: expected HTTP 201, got {} with {}",
        retired.status, retired.raw
    );
    let retired_control_id = retired.root().text_at("Id").unwrap_or_default().to_string();
    let deleted = call(
        router,
        "DELETE",
        &format!("/{API_VERSION}/origin-access-control/{retired_control_id}"),
        None,
        Some(retired.header("etag")),
    )
    .await;
    assert_eq!(
        deleted.status, 204,
        "case retiring that control: expected HTTP 204, got {} with {}",
        deleted.status, deleted.raw
    );

    let distribution = create_distribution(
        router,
        &config("the distribution these rows name", "oac-store-resolved").xml(),
    )
    .await;
    assert_eq!(
        distribution.status, 201,
        "case creating the distribution: expected HTTP 201, got {} with {}",
        distribution.status, distribution.raw
    );

    let identity = call(
        router,
        "POST",
        &format!("/{API_VERSION}/origin-access-identity/cloudfront"),
        Some(&origin_access_identity_xml("oac-store-resolved-oai")),
        None,
    )
    .await;
    assert_eq!(
        identity.status, 201,
        "case creating the origin access identity: expected HTTP 201, got {} with {}",
        identity.status, identity.raw
    );

    let key = create_key(
        router,
        &Key {
            case: "the public key these rows name".to_string(),
            caller_reference: "oac-store-resolved-key".to_string(),
            name: "oac-store-resolved-key".to_string(),
            encoded_key: pem(2, 'B'),
            comment: None,
        }
        .xml(),
    )
    .await;
    assert_eq!(
        key.status, 201,
        "case creating the public key: expected HTTP 201, got {} with {}",
        key.status, key.raw
    );

    Held {
        control,
        control_id,
        control_document,
        control_etag,
        distribution_id: distribution
            .root()
            .text_at("Id")
            .unwrap_or_default()
            .to_string(),
        origin_access_identity_id: identity
            .root()
            .text_at("Id")
            .unwrap_or_default()
            .to_string(),
        public_key_id: key.root().text_at("Id").unwrap_or_default().to_string(),
        retired_control_id,
    }
}

/// The values no record of any kind answers to, each a (case, id) pair — the rows vary the FORM
/// a value that names nothing can take, inside the identifier alphabet and outside it, which is
/// what the routes that READ a form tell the two sentences apart by ([`expected_for`]).
fn names_no_record(held: &Held) -> Vec<(String, String)> {
    let minted = &held.control_id;
    let body = &minted[1..];
    vec![
        // The shape a caller invents for a resource of its own: lower case around hyphens.
        (
            "a hyphenated lower-case token a caller made up".to_string(),
            "nonexistent-origin-access-control".to_string(),
        ),
        (
            "an identifier of the shared mint that was never minted".to_string(),
            format!("E{}", "0".repeat(body.len())),
        ),
        (
            "a body far wider than this service issues".to_string(),
            format!("E{}", "A".repeat(120)),
        ),
        ("a single character".to_string(), "E".to_string()),
        (
            "a minted identifier in lower case".to_string(),
            minted.to_lowercase(),
        ),
        (
            "a minted identifier in mixed case".to_string(),
            mixed_case(minted),
        ),
        (
            "a UUID, the namespace the policy kinds are keyed by".to_string(),
            "3f2504e0-4f89-11d3-9a0c-0305e82c3301".to_string(),
        ),
        (
            "a token around an underscore".to_string(),
            "oac_absent_control".to_string(),
        ),
        ("a bare word".to_string(), "nonexistent".to_string()),
        (
            "a domain name rather than an identifier".to_string(),
            "d111111abcdef8.cloudfront.net".to_string(),
        ),
        (
            "the live control's name rather than its identifier".to_string(),
            LIVE_CONTROL_NAME.to_string(),
        ),
        (
            "the identifier of a control a delete retired".to_string(),
            held.retired_control_id.clone(),
        ),
    ]
}

/// The identifiers this account really holds a record of ANOTHER kind under, each a (case, id)
/// pair — the rows vary WHICH kind holds the record the value names.
fn names_another_kinds_record(held: &Held) -> Vec<(String, String)> {
    vec![
        (
            "a live distribution's identifier".to_string(),
            held.distribution_id.clone(),
        ),
        (
            "a live origin access identity's identifier".to_string(),
            held.origin_access_identity_id.clone(),
        ),
        (
            "a live public key's identifier".to_string(),
            held.public_key_id.clone(),
        ),
    ]
}

/// Whether `value` is written in the characters CloudFront writes an entity identifier in:
/// decimal digits and uppercase ASCII letters, and nothing else.
fn in_the_identifier_alphabet(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
}

/// The sentence `route` owes an `Id` the account holds no control under: the control reported
/// ABSENT for a value written in the identifier alphabet, which could have been issued, and — on
/// the routes that read a form — the identifier they cannot READ for one written outside it,
/// which never was an identifier of this service at all.
fn expected_for(route: Route, id: &str) -> &'static str {
    if in_the_identifier_alphabet(id) {
        NO_SUCH_CONTROL
    } else {
        route.cannot_read()
    }
}

/// `value` with every other character lower-cased — an alphabet no identifier of this mint is
/// written in, built from one this account really issued.
fn mixed_case(value: &str) -> String {
    value
        .chars()
        .enumerate()
        .map(|(index, character)| {
            if index % 2 == 0 {
                character
            } else {
                character.to_ascii_lowercase()
            }
        })
        .collect()
}

/// Assert one refusal: the status, the code, the sentence the rule owes, that the OTHER sentence
/// was not served, and that nothing of the submitted value reached the wire.
fn assert_refused(answer: &Answer, case: &str, id: &str, expected: &str) {
    assert_eq!(
        answer.status, 404,
        "case {case}: expected HTTP 404, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        NO_SUCH_CONTROL_CODE,
        "case {case}: expected {NO_SUCH_CONTROL_CODE}, got {:?} with {}",
        answer.error_code(),
        answer.raw
    );
    let message = answer.root().find_text("Message").unwrap_or_default();
    assert_eq!(
        message, expected,
        "case {case}: expected the sentence {expected:?}, got {message:?}"
    );
    let other = if expected == NO_SUCH_CONTROL {
        UNREADABLE_IDENTIFIER
    } else {
        NO_SUCH_CONTROL
    };
    assert_ne!(
        message, other,
        "case {case}: expected the sentence {expected:?} rather than the other condition's \
         {other:?}, got {message:?}"
    );
    if id.len() >= 8 {
        assert!(
            !answer.raw.contains(id),
            "case {case}: the refusal echoed {id:?} back in {}",
            answer.raw
        );
    }
}

/// Assert the live control is still served at its own identifier, reporting the configuration
/// its create submitted.
async fn assert_live_control_reads_back(router: &MultiServiceRouter, held: &Held, context: &str) {
    let read = read_config(router, &held.control_id).await;
    assert_eq!(
        read.status, 200,
        "case {context}: expected HTTP 200 from GetOriginAccessControlConfig, got {} with {}",
        read.status, read.raw
    );
    let served = read.root();
    assert_eq!(
        served.name(),
        "OriginAccessControlConfig",
        "case {context}: expected the configuration as the payload, got {}",
        read.raw
    );
    held.control.assert_matches(served, context, &read.raw);
}

/// RULE: the configuration document read resolves every `Id` against the STORE — it reads
/// nothing of the way the value is written — so an `Id` the account holds no record under is the
/// control reported ABSENT whatever its alphabet, width or namespace letter, while the control's
/// OWN read tells the same values apart by the alphabet they are written in.
#[tokio::test]
async fn an_identifier_that_names_no_record_is_the_absent_control_on_the_config_read() {
    let router = emulator();
    let held = held(&router).await;

    for (case, id) in names_no_record(&held) {
        let answer = read_config(&router, &id).await;
        assert_refused(
            &answer,
            &format!("GetOriginAccessControlConfig with {case} ({id:?})"),
            &id,
            NO_SUCH_CONTROL,
        );

        // The same value on the route addressed by the CONTROL, which reads the alphabet first:
        // the two routes answer one code and one status, and the per-route split is what decides
        // the sentence.
        let own = get_control(&router, &id).await;
        assert_refused(
            &own,
            &format!("GetOriginAccessControl with {case} ({id:?})"),
            &id,
            expected_for(Route::Get, &id),
        );
    }

    assert_live_control_reads_back(&router, &held, "after every refusal").await;
}

/// RULE: an `Id` this account really holds a record of ANOTHER kind under names that record, so
/// the control's own read reports the identifier it cannot READ for it — while the configuration
/// document read, which reads no record of another kind, reports the control that is ABSENT,
/// both under the same code and status.
#[tokio::test]
async fn an_identifier_that_names_another_kinds_record_is_told_apart_per_route() {
    let router = emulator();
    let held = held(&router).await;

    for (case, id) in names_another_kinds_record(&held) {
        let answer = read_config(&router, &id).await;
        assert_refused(
            &answer,
            &format!("GetOriginAccessControlConfig with {case} ({id:?})"),
            &id,
            NO_SUCH_CONTROL,
        );

        let own = get_control(&router, &id).await;
        assert_refused(
            &own,
            &format!("GetOriginAccessControl with {case} ({id:?})"),
            &id,
            UNREADABLE_IDENTIFIER,
        );
    }

    assert_live_control_reads_back(&router, &held, "after every refusal").await;
}

/// RULE, across the routes addressed by that `Id`: all four answer one code and one status, and
/// each states the condition IT reads — the three addressed by the control report the identifier
/// they cannot read for a value naming another kind's record, and the configuration document
/// read reports the control that is absent for every value it cannot resolve.
#[tokio::test]
async fn every_route_addressed_by_the_identifier_states_the_condition_it_reads() {
    let router = emulator();
    let held = held(&router).await;

    for route in ROUTES {
        for (case, id, expected) in [
            (
                "an identifier of the mint's alphabet that names no record",
                "E00000000000Z".to_string(),
                NO_SUCH_CONTROL,
            ),
            (
                "a live distribution's identifier",
                held.distribution_id.clone(),
                route.cannot_read(),
            ),
        ] {
            let answer = route
                .send(&router, &id, &held.control_document, &held.control_etag)
                .await;
            assert_refused(
                &answer,
                &format!("{route:?} with {case} ({id:?})"),
                &id,
                expected,
            );
        }
    }

    assert_live_control_reads_back(&router, &held, "after every route refused").await;
}

/// RULE, as the reads it governs: reporting either condition changes nothing, so the same `Id`
/// earns the same answer however often it is asked for, and the control the account holds is
/// served at its own identifier until a delete retires it and reported absent afterwards.
#[tokio::test]
async fn reporting_an_unresolved_identifier_leaves_the_next_caller_the_same_answer() {
    let router = emulator();
    let held = held(&router).await;

    for (case, id) in [
        (
            "an identifier of the mint's alphabet that names no record",
            "E00000000000Z".to_string(),
        ),
        (
            "a live distribution's identifier",
            held.distribution_id.clone(),
        ),
    ] {
        for attempt in 1..=3 {
            let answer = read_config(&router, &id).await;
            assert_refused(
                &answer,
                &format!("GetOriginAccessControlConfig attempt {attempt} with {case} ({id:?})"),
                &id,
                NO_SUCH_CONTROL,
            );
        }
    }

    assert_live_control_reads_back(&router, &held, "before the delete").await;
    let deleted = call(
        &router,
        "DELETE",
        &format!("/{API_VERSION}/origin-access-control/{}", held.control_id),
        None,
        Some(&held.control_etag),
    )
    .await;
    assert_eq!(
        deleted.status, 204,
        "case deleting the live control: expected HTTP 204, got {} with {}",
        deleted.status, deleted.raw
    );

    for attempt in 1..=2 {
        let answer = read_config(&router, &held.control_id).await;
        assert_refused(
            &answer,
            &format!("GetOriginAccessControlConfig attempt {attempt} after the delete"),
            &held.control_id,
            NO_SUCH_CONTROL,
        );
    }
}
