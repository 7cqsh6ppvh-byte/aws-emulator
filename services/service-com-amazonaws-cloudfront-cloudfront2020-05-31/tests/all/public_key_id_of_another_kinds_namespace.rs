// SPDX-License-Identifier: CC0-1.0

//! WHAT a public key route answers a submitted `Id` it cannot resolve, over every form this
//! service issues an identifier for one of its OTHER kinds in, end to end over HTTP.
//!
//! RULE under test: `GetPublicKey`, `GetPublicKeyConfig`, `UpdatePublicKey` and
//! `DeletePublicKey` model ONE error for an `Id` they cannot resolve — `NoSuchPublicKey` (404),
//! beside `AccessDenied`, and no argument error at all
//! (`smithy_query(query="operation",operation="GetPublicKey,GetPublicKeyConfig,UpdatePublicKey,\
//! DeletePublicKey")`, over an `Id` that is a plain `string` `@httpLabel` with no `@pattern` and
//! no `@length`) — so these routes read NOTHING of the submitted value before they resolve it:
//! there is no modelled form for a value to break, and WHICH identifier of this kind was ever
//! issued is a property of the STORE rather than of the value. Every `Id` the account holds no
//! key under is therefore the key reported ABSENT, under the one 404 and its fixed absent-key
//! sentence — including an `Id` that IS an identifier CloudFront issued for another kind of this
//! service, which names that other kind's record and so resolves to no public key here either.
//! None of these routes ever answers the malformed-argument sentence, which tells a caller its
//! own identifier handling is broken.
//!
//! The rows span what the rule generalises over — the FORM the submitted value is written in,
//! across every namespace and mint this service issues an identifier in: a live distribution id
//! and a live key group's UUID (both minted here, so they really name another kind's record),
//! both field-level encryption namespaces, each namespace LABEL this service mints an opaque
//! identifier under, the Anycast static IP list's form, the public key's own letter at widths no
//! identifier of it is issued at (one short, one long, the bare letter), another kind's letter at
//! a width no identifier is issued at, the issued form never minted, a letter no kind issues
//! under, lower case, separators, a caller reference and a bare digit. Each row is driven through
//! all four operations addressed by a public key `Id`, and the key the account really holds is
//! read back afterwards: these are reporting calls and refused mutations, so none of them may
//! change what a later caller sees.
//!
//! The widths are read off identifiers this test MINTED rather than written out here, so no row
//! can drift from the form the service issues; the namespace labels and the Anycast form come
//! from the crate's own constants, which is where this service's mint is stated.
//!
//! The wire harness and the create helpers are the crate's own, reused rather than copied.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::{
    ANYCAST_IP_LIST_ID_HEX_LEN, ANYCAST_IP_LIST_ID_PREFIX, CONNECTION_FUNCTION_ID_PREFIX,
    CONNECTION_GROUP_ID_PREFIX, DISTRIBUTION_TENANT_ID_PREFIX,
    FIELD_LEVEL_ENCRYPTION_CONFIG_ID_PREFIX, FIELD_LEVEL_ENCRYPTION_PROFILE_ID_PREFIX,
    OPAQUE_ID_BODY_LEN, PUBLIC_KEY_ID_PREFIX, TRUST_STORE_ID_PREFIX, VPC_ORIGIN_ID_PREFIX,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{call, config, emulator, Answer, API_VERSION};
use crate::key_group_lifecycle::{create_group, Group};
use crate::public_key_delete::delete_key;
use crate::public_key_lifecycle::{create_key, get_key, pem, Key};
use crate::web_acl_association::create as create_distribution_returning_id;

/// The sentence `NoSuchPublicKey` carries for an `Id` the account holds no key under, written out
/// here rather than read off the crate under test: the WORDING is what these rows are held to.
const NO_SUCH_PUBLIC_KEY: &str = "The specified CloudFront public key does not exist.";

/// The malformed-argument sentence this service words an identifier it cannot READ with, written
/// out here so the rows below can assert that NO public key route ever reaches for it.
const UNREADABLE_IDENTIFIER: &str = "Id format is invalid";

/// The caller reference and name every record this suite stands up is created under — lower case
/// around separators, which is also the shape of a name a caller gives a resource of its own.
const REFERENCE: &str = "public-key-another-kinds-namespace";

/// `GET /2020-05-31/public-key/{Id}/config` — the second reader of the one stored record.
async fn get_key_config(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/public-key/{id}/config"),
        None,
        None,
    )
    .await
}

/// `PUT /2020-05-31/public-key/{Id}/config` with the `PublicKeyConfig` document `body`, under the
/// version token `if_match`.
async fn update_key(router: &MultiServiceRouter, id: &str, body: &str, if_match: &str) -> Answer {
    call(
        router,
        "PUT",
        &format!("/{API_VERSION}/public-key/{id}/config"),
        Some(body),
        Some(if_match),
    )
    .await
}

/// A body of `width` characters of the identifier alphabet, cycling its digits and uppercase
/// letters so no row is a value this emulator ever minted.
fn alphabet_body(width: usize) -> String {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// A body of `width` characters of the base62 alphabet an OPAQUE namespaced identifier is written
/// in, so a row carrying one is written exactly as this service issues such an identifier.
fn opaque_body(width: usize) -> String {
    "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// The rows every assertion below runs over: `(case, the `Id` submitted, the sentence the one
/// code carries for it — the absent-key sentence for every form, which is the rule)`.
///
/// `issued` is the width a public key id is written at, read off one this test minted.
fn rows(issued: usize, distribution_id: String, group_id: String, stored: &str) -> Vec<(String, String, &'static str)> {
    let body = alphabet_body(issued - 1);
    let opaque = opaque_body(OPAQUE_ID_BODY_LEN);
    let mut rows: Vec<(String, String, &'static str)> = vec![
        // Identifiers of another kind this account REALLY holds, minted by their own creates.
        (
            "a live distribution id".to_string(),
            distribution_id,
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "a live key group id, drawn as a UUID".to_string(),
            group_id,
            NO_SUCH_PUBLIC_KEY,
        ),
        // The other two namespaces of the LETTER mint.
        (
            "a field-level encryption profile id".to_string(),
            format!("{FIELD_LEVEL_ENCRYPTION_PROFILE_ID_PREFIX}{body}"),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "a field-level encryption configuration id".to_string(),
            format!("{FIELD_LEVEL_ENCRYPTION_CONFIG_ID_PREFIX}{body}"),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "another kind's letter at a width no identifier is issued at".to_string(),
            format!("E{body}{body}"),
            NO_SUCH_PUBLIC_KEY,
        ),
        // The public key's OWN letter at a width no identifier of it is issued at: the value
        // claims this namespace without being written as one of its identifiers.
        (
            "the public key's own letter over a body one character short".to_string(),
            format!("{PUBLIC_KEY_ID_PREFIX}{}", &body[..body.len() - 1]),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "the public key's own letter over a body one character too long".to_string(),
            format!("{PUBLIC_KEY_ID_PREFIX}{body}7"),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "the public key's own namespace letter with no body at all".to_string(),
            PUBLIC_KEY_ID_PREFIX.to_string(),
            NO_SUCH_PUBLIC_KEY,
        ),
        // The Anycast static IP list's own form: its label over lower-case hex of the width this
        // service issues one at.
        (
            "an Anycast static IP list id".to_string(),
            format!(
                "{ANYCAST_IP_LIST_ID_PREFIX}{}",
                "0123456789abcdef0"
                    .chars()
                    .cycle()
                    .take(ANYCAST_IP_LIST_ID_HEX_LEN)
                    .collect::<String>()
            ),
            NO_SUCH_PUBLIC_KEY,
        ),
        // Values that claim no namespace of this service at all.
        (
            "a public key id of this namespace that was never minted".to_string(),
            format!("{PUBLIC_KEY_ID_PREFIX}{body}"),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "a letter no kind of this service issues an identifier under".to_string(),
            format!("W{body}"),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "an uppercase word wider than any identifier is issued at".to_string(),
            format!("NONEXISTENTRECORD{body}"),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "the stored id in lower case".to_string(),
            stored.to_lowercase(),
            NO_SUCH_PUBLIC_KEY,
        ),
        (
            "a name a caller writes for a resource of its own".to_string(),
            format!("{REFERENCE}-absent"),
            NO_SUCH_PUBLIC_KEY,
        ),
        ("a bare digit".to_string(), "4".to_string(), NO_SUCH_PUBLIC_KEY),
    ];
    // Every namespace LABEL this service mints an opaque identifier under, each over a body of
    // the width it issues one at: the value IS an identifier of that kind. The labels this
    // service writes over a body of the identifier ALPHABET instead (a VPC origin, a trust
    // store) carry that body, so each row is written exactly as its own kind's ids are issued.
    for (kind, label) in [
        ("a distribution tenant id", DISTRIBUTION_TENANT_ID_PREFIX),
        ("a connection group id", CONNECTION_GROUP_ID_PREFIX),
        ("a connection function id", CONNECTION_FUNCTION_ID_PREFIX),
    ] {
        rows.push((
            kind.to_string(),
            format!("{label}{opaque}"),
            NO_SUCH_PUBLIC_KEY,
        ));
    }
    for (kind, label) in [
        ("a VPC origin id", VPC_ORIGIN_ID_PREFIX),
        ("a trust store id", TRUST_STORE_ID_PREFIX),
    ] {
        rows.push((
            kind.to_string(),
            format!("{label}{body}"),
            NO_SUCH_PUBLIC_KEY,
        ));
    }
    rows
}

/// RULE: over all four operations addressed by a public key `Id`, the one 404 code carries the
/// absent-key sentence for EVERY value the store holds no key under — every form this service
/// issues an identifier for another of its kinds in included — and never the sentence for an
/// identifier a route cannot read.
#[tokio::test]
async fn an_identifier_of_another_kind_is_resolved_against_the_public_key_store() {
    let router = emulator();

    // The one key the account holds, plus a distribution and a key group whose ids are MINTED
    // here rather than written by hand, so those rows carry real identifiers of other kinds.
    let present = Key {
        case: "the one key the account holds".to_string(),
        caller_reference: REFERENCE.to_string(),
        name: REFERENCE.to_string(),
        encoded_key: pem(2, 'N'),
        comment: Some("the key every refusal below must leave alone".to_string()),
    };
    let created = create_key(&router, &present.xml()).await;
    assert_eq!(
        created.status, 201,
        "expected HTTP 201 from CreatePublicKey, got {} with {}",
        created.status, created.raw
    );
    let known = created.root().text_at("Id").unwrap_or_default().to_string();
    let etag = created.header("etag").to_string();
    let issued = known.chars().count();
    assert!(
        issued > 2,
        "expected a minted public key id with a body to measure, got {known:?}"
    );

    let (distribution_id, _) = create_distribution_returning_id(
        &router,
        "a distribution whose id is of another namespace",
        &config(REFERENCE, REFERENCE).xml(),
    )
    .await;
    let group_answer = create_group(
        &router,
        &Group {
            case: "a key group whose id is a UUID".to_string(),
            name: REFERENCE.to_string(),
            items: vec![known.clone()],
            comment: None,
        }
        .xml(),
    )
    .await;
    assert_eq!(
        group_answer.status, 201,
        "expected HTTP 201 from CreateKeyGroup, got {} with {}",
        group_answer.status, group_answer.raw
    );
    let group_id = group_answer
        .root()
        .text_at("Id")
        .unwrap_or_default()
        .to_string();

    let body = Key {
        comment: Some("never stored".to_string()),
        ..present.clone()
    }
    .xml();

    for (case, id, expected) in rows(issued, distribution_id, group_id, &known) {
        assert_ne!(
            id, known,
            "case {case:?}: the value submitted must not be the id the store holds"
        );
        for (operation, answer) in [
            ("GetPublicKey", get_key(&router, &id).await),
            ("GetPublicKeyConfig", get_key_config(&router, &id).await),
            (
                "UpdatePublicKey",
                update_key(&router, &id, &body, &etag).await,
            ),
            (
                "DeletePublicKey",
                delete_key(&router, &id, Some(&etag)).await,
            ),
        ] {
            assert_eq!(
                answer.status, 404,
                "case {case:?} ({operation}, Id {id:?}): expected HTTP 404, got {} with {}",
                answer.status, answer.raw
            );
            assert_eq!(
                answer.error_code(),
                "NoSuchPublicKey",
                "case {case:?} ({operation}, Id {id:?}): expected NoSuchPublicKey, got {}",
                answer.raw
            );
            let message = answer.root().find_text("Message").unwrap_or_default();
            assert_eq!(
                message, expected,
                "case {case:?} ({operation}, Id {id:?}): expected {expected:?}, got {message:?}"
            );
            assert_ne!(
                message, UNREADABLE_IDENTIFIER,
                "case {case:?} ({operation}, Id {id:?}): no public key route reads the \
                 identifier's form, so none may answer the malformed-argument sentence"
            );
            assert!(
                !message.contains(id.as_str()),
                "case {case:?} ({operation}): both sentences are fixed text, so the refusal must \
                 not echo the Id, got {message:?}"
            );
        }
    }

    // The control: the key the account really holds still answers, under the version token its
    // create handed out, so not one of those refusals touched the record.
    let still = get_key(&router, &known).await;
    assert_eq!(
        still.status, 200,
        "expected the stored key to still answer, got {} with {}",
        still.status, still.raw
    );
    assert_eq!(
        still.header("etag"),
        etag,
        "expected the stored key to keep its version token, got {:?}",
        still.header("etag")
    );
}
