// SPDX-License-Identifier: CC0-1.0

//! The element a SAML provider's KEY HASHES travel under, end to end over the awsQuery wire.
//!
//! RULE: the key hashes a read of a SAML provider reports are carried under the element IAM
//! names them by — `SAMLKeyHash` inside `GetSAMLProviderResult`, one `<member>` per identity
//! provider issuer, each pairing that issuer's `IssuerURL` with a `KeyHashes` list of one
//! digest per signing key — and never under the Smithy member's own spelling, which no
//! client reads. On the awsQuery wire the element name IS the member a client addresses, so
//! a relying party that pins the IdP's signing material, or verifies a rotation by the hash
//! changing, finds the hashes only when the element is the one IAM serves. The pairing
//! itself is derived from the STORED metadata document, so it follows the document a create
//! or an update left behind.
//!
//! The rows differ along what the rule generalises over: how many signing keys the document
//! publishes (none, one, several), what each key is published FOR, how the document is
//! spelled and nests its entity, the issuer it names, and whether the document reporting was
//! the create's or a later update's. Every key is a real key pair and certificate built by
//! `rcgen` — something other than the code under test — so the digest reported is checked
//! against the key the document actually published.
//!
//! The awsQuery harness (router, call, element, elements) is the one
//! `tests/all/user_lifecycle.rs` owns and every suite in this crate shares; the fixture
//! documents are the ones `tests/all/saml_provider_metadata.rs` builds.

use smithy_server_runtime::MultiServiceRouter;

use crate::open_id_connect_providers::list_members;
use crate::role_lifecycle::{borrowed, param};
use crate::saml_provider_listing::split_element;
use crate::saml_provider_metadata::{DocumentForm, PublishedKey, metadata_document, signing_key};
use crate::user_lifecycle::{call, element, elements, router};

/// The element IAM carries a SAML provider's key hashes under. RECORDED behaviour: the model
/// declares the member `SAMLKeyHashes` and carries no `@xmlName`
/// (`smithy_query(query="shape", shape="GetSAMLProviderResponse")`), while the wire names the
/// element `SAMLKeyHash`.
const KEY_HASH_ELEMENT: &str = "SAMLKeyHash";

/// The element name the MODEL spells the member with, which the wire must not use: a
/// response naming it this way carries the hashes where no client looks for them.
const MODELLED_MEMBER_NAME: &str = "SAMLKeyHashes";

/// One provider this suite stands up: the document it holds, and what the read must report
/// for it.
struct KeyHashCase {
    /// `Name` — pattern `^[\w._-]+$` (`CreateSAMLProvider$Name`).
    name: &'static str,
    /// How the row's document is spelled.
    form: DocumentForm,
    /// The issuer the document names, which is the `IssuerURL` the entry pairs.
    entity_id: &'static str,
    /// The keys the document publishes, in document order.
    keys: Vec<PublishedKey>,
}

impl KeyHashCase {
    fn document(&self) -> String {
        metadata_document(self.form, self.entity_id, None, &self.keys)
    }

    /// The digests the read must report: one per SIGNING key the document publishes — a
    /// descriptor naming no purpose publishes a signing key too (OASIS "Metadata for SAML
    /// V2.0" §2.4.1.1) — in document order, each computed in this file from the generated
    /// key rather than read out of a response.
    fn expected_hashes(&self) -> Vec<String> {
        self.keys
            .iter()
            .filter(|published| {
                published
                    .purpose
                    .is_none_or(|purpose| purpose == "signing")
            })
            .map(|published| published.key.key_hash.clone())
            .collect()
    }
}

/// The table: a document publishing nothing, one publishing a single key, one publishing
/// three, and one publishing a signing key beside a key published for encryption only — each
/// spelled a different way and naming a different issuer.
fn cases() -> Vec<KeyHashCase> {
    vec![
        KeyHashCase {
            name: "NoPublishedKey",
            form: DocumentForm::Entity,
            entity_id: "https://no-keys.example.com/saml",
            keys: Vec::new(),
        },
        KeyHashCase {
            name: "OnePublishedKey",
            form: DocumentForm::PrefixedEntity,
            entity_id: "https://one-key.example.org/metadata",
            keys: vec![PublishedKey {
                purpose: Some("signing"),
                key: signing_key("one-key.example.org"),
            }],
        },
        KeyHashCase {
            name: "ThreePublishedKeys",
            form: DocumentForm::EntityGroup,
            entity_id: "urn:example:idp:three",
            keys: vec![
                PublishedKey {
                    purpose: Some("signing"),
                    key: signing_key("first.example.net"),
                },
                PublishedKey {
                    // A descriptor naming no purpose publishes a key usable for signing.
                    purpose: None,
                    key: signing_key("second.example.net"),
                },
                PublishedKey {
                    purpose: Some("signing"),
                    key: signing_key("third.example.net"),
                },
            ],
        },
        KeyHashCase {
            name: "SigningBesideEncryption",
            form: DocumentForm::Entity,
            entity_id: "https://mixed.example.com/idp",
            keys: vec![
                PublishedKey {
                    purpose: Some("encryption"),
                    key: signing_key("encrypting.example.com"),
                },
                PublishedKey {
                    purpose: Some("signing"),
                    key: signing_key("signing.example.com"),
                },
            ],
        },
    ]
}

/// Create one fixture provider, answering the ARN the create reported.
async fn create_provider(router: &MultiServiceRouter, name: &str, document: &str) -> String {
    let params = vec![param("Name", name), param("SAMLMetadataDocument", document)];
    let (status, body) = call(router, "CreateSAMLProvider", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {name:?}: the fixture provider must be created, got {status}: {body}"
    );
    element(&body, "SAMLProviderArn")
}

/// Read one provider back through `GetSAMLProvider`.
async fn read_provider(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let params = vec![param("SAMLProviderArn", arn)];
    let (status, body) = call(router, "GetSAMLProvider", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetSAMLProvider, got {status}: {body}"
    );
    body
}

/// The issuers and the digests the key-hash element of `body` reports, read under the
/// element IAM names it by — and asserted to be reported under NO other name.
fn reported_pairing(case: &str, body: &str) -> (Vec<String>, Vec<String>) {
    assert!(
        !body.contains(MODELLED_MEMBER_NAME),
        "case {case:?}: the key hashes must travel under <{KEY_HASH_ELEMENT}>, not under \
         <{MODELLED_MEMBER_NAME}>, got {body}"
    );
    let Some((entries, _)) = split_element(body, KEY_HASH_ELEMENT) else {
        panic!("case {case:?}: the response must carry a <{KEY_HASH_ELEMENT}> element, got {body}");
    };
    (
        elements(entries, "IssuerURL"),
        list_members(entries, "KeyHashes"),
    )
}

/// RULE: the read reports every signing key the stored document publishes, under the element
/// IAM names the key hashes by, paired with the issuer that document names.
#[tokio::test]
async fn a_read_reports_the_key_hashes_under_the_element_iam_names_them_by() {
    let router = router();

    for case in cases() {
        let arn = create_provider(&router, case.name, &case.document()).await;
        let read = read_provider(&router, case.name, &arn).await;
        let (issuers, hashes) = reported_pairing(case.name, &read);

        let expected = case.expected_hashes();
        assert_eq!(
            hashes, expected,
            "case {:?}: expected the digest of each published signing key in document order, \
             {expected:?}, got {hashes:?}",
            case.name
        );
        // One document names ONE issuer, so a document publishing a key pairs exactly that
        // issuer with the digests, and one publishing none pairs nothing.
        let expected_issuers: Vec<String> = match expected.is_empty() {
            true => Vec::new(),
            false => vec![case.entity_id.to_string()],
        };
        assert_eq!(
            issuers, expected_issuers,
            "case {:?}: expected the issuer(s) {expected_issuers:?}, got {issuers:?}",
            case.name
        );
    }
}

/// RULE, continued: the pairing is derived from the STORED document, so replacing the
/// document through `UpdateSAMLProvider` reports the new issuer and the new digests under the
/// same element, and nothing of the old ones.
#[tokio::test]
async fn the_reported_pairing_follows_the_stored_document() {
    let router = router();
    // The rows a rotation can go between: a document with keys replaced by one with other
    // keys and another issuer, and a document with none replaced by one with keys.
    let rows: [(&str, usize, usize); 2] = [("KeysRotated", 1, 2), ("KeysAdded", 0, 1)];

    for (name, before_keys, after_keys) in rows {
        let before = KeyHashCase {
            name,
            form: DocumentForm::Entity,
            entity_id: "https://before.example.com/saml",
            keys: (0..before_keys)
                .map(|index| PublishedKey {
                    purpose: Some("signing"),
                    key: signing_key(&format!("before-{index}.example.com")),
                })
                .collect(),
        };
        let arn = create_provider(&router, name, &before.document()).await;
        let read = read_provider(&router, name, &arn).await;
        assert_eq!(
            reported_pairing(name, &read).1,
            before.expected_hashes(),
            "case {name:?}: the created document's digests must be reported first, got {read}"
        );

        let after = KeyHashCase {
            name,
            form: DocumentForm::PrefixedEntity,
            entity_id: "https://after.example.com/saml",
            keys: (0..after_keys)
                .map(|index| PublishedKey {
                    purpose: Some("signing"),
                    key: signing_key(&format!("after-{index}.example.com")),
                })
                .collect(),
        };
        let params = vec![
            param("SAMLProviderArn", &arn),
            param("SAMLMetadataDocument", &after.document()),
        ];
        let (status, body) = call(&router, "UpdateSAMLProvider", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {name:?}: UpdateSAMLProvider must succeed, got {status}: {body}"
        );

        let read = read_provider(&router, name, &arn).await;
        let (issuers, hashes) = reported_pairing(name, &read);
        assert_eq!(
            hashes,
            after.expected_hashes(),
            "case {name:?}: expected the replacing document's digests, got {hashes:?}"
        );
        assert_eq!(
            issuers,
            vec![after.entity_id.to_string()],
            "case {name:?}: expected the replacing document's issuer, got {issuers:?}"
        );
        for stale in before.expected_hashes() {
            assert!(
                !hashes.contains(&stale),
                "case {name:?}: the replaced document's digest {stale:?} must not be \
                 reported, got {hashes:?}"
            );
        }
    }
}

/// RULE, continued: reporting the hashes is a READ — two reads of one provider report the
/// same pairing under the same element, and nothing of the provider changes by being read.
#[tokio::test]
async fn two_reads_report_the_same_pairing() {
    let router = router();

    for case in cases() {
        let arn = create_provider(&router, case.name, &case.document()).await;
        let first = reported_pairing(case.name, &read_provider(&router, case.name, &arn).await);
        let second = reported_pairing(case.name, &read_provider(&router, case.name, &arn).await);
        assert_eq!(
            first, second,
            "case {:?}: two reads must report the same pairing, got {first:?} then {second:?}",
            case.name
        );
    }
}
