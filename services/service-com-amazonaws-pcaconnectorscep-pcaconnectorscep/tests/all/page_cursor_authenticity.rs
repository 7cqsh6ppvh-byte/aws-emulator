// SPDX-License-Identifier: CC0-1.0

//! A `NextToken` names a position in a listing of this service only when THIS store
//! authenticated it.
//!
//! Both `@paginated` operations hand the caller an opaque cursor and are handed one back. The
//! position travels inside the token — nothing is kept on the side to look up — so a read
//! that checks only the token's SHAPE honours any value of that shape, and a caller can name
//! a position the listing never offered. What the model documents for such a value is a
//! refusal: `ValidationException`'s own doc names "an invalid pagination token" as one of its
//! cases.
//!
//! The rows below are the forms a value a caller assembles can take, from both listings:
//! a plaintext cursor with no authenticator at all (including the self-describing form this
//! service once minted), an authenticator the caller made up, one computed under another
//! store's secret, an issued token with a byte changed, truncated or extended, the sibling
//! listing's own issued token, and a value that is not the rendering at all. Each is a row
//! against both listings, so neither can be lenient where the other is strict, and the
//! positive rows hold the other side of the rule: a cursor this store DID issue resumes
//! exactly where its page ended, whatever the page size, and the value it hands back is
//! inside `NextToken`'s own constraints.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pcaconnectorscep_pcaconnectorscep as scep;

use crate::harness::{self, label, new_router, Answer};

/// The Region every call of this suite is addressed at and signed for.
const REGION: &str = "eu-west-2";

/// Private-CA ARNs matching `CertificateAuthorityArn`'s own pattern, one per connector the
/// fixture creates, so the records a page reports are not all alike.
const CA_ARNS: &[&str] = &[
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/11111111-2222-3333-4444-555555555555",
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/0123456f-89ab-cdef-0123-456789abcdef",
];

/// How many connectors — and how many challenges of one connector — the fixture holds, so
/// every page size below leaves a page to resume.
const RECORDS: usize = 3;

/// `NextToken`'s published bounds (smithy_query: shape NextToken, `@length(1, 1000)`), which
/// an issued token has to fit inside: a value the member it comes back on cannot carry names
/// a page the caller could never fetch.
const NEXT_TOKEN_MIN_LENGTH: usize = 1;
/// The upper published bound of `NextToken`.
const NEXT_TOKEN_MAX_LENGTH: usize = 1000;

/// The sentence both listings refuse a token they did not issue with. Spelled here rather
/// than read back out of the implementation, so the wording is pinned by the test.
const UNMINTED_TOKEN_MESSAGE: &str = "Invalid pagination token: it was not issued by this service";

/// The marker the self-describing cursor plaintext this service once minted carried: a FIXED,
/// public string, which is exactly why a caller could assemble a token out of it. A row below
/// sends that form, so the listing cannot go back to honouring it.
const FORMER_CURSOR_PREFIX: &str = "pca-connector-scep-after:";

/// One of the two `@paginated` listings, as a case drives it: how a page request is
/// addressed, which member carries the items, and the scope its cursors are issued under.
struct Listing {
    /// The operation's name, for a case label.
    name: &'static str,
    /// The connector whose challenges are listed, or `None` for the connector listing.
    connector: Option<String>,
    /// The output member the page's records come back under.
    items: &'static str,
    /// The cursor scope this listing issues under, from the service's own spelling of it.
    scope: String,
}

impl Listing {
    /// One page request carrying `params` (`MaxResults`, `NextToken`), addressed at this
    /// listing's own endpoint.
    async fn page(&self, router: &MultiServiceRouter, params: &str) -> Answer {
        let path = match &self.connector {
            Some(arn) => format!(
                "/challengeMetadata?ConnectorArn={}&{params}",
                label(arn)
            ),
            None => format!("/connectors?{params}"),
        };
        harness::call(router, REGION, "GET", &path, None).await
    }

    /// The `Arn` of every record one page reports, in the order the page reports them.
    fn arns(&self, answer: &Answer) -> Vec<String> {
        answer.body[self.items]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "{}: expected a `{}` array in {:?}",
                    self.name, self.items, answer.body
                )
            })
            .iter()
            .map(|entry| {
                entry["Arn"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{}: expected an `Arn` in {entry:?}", self.name))
                    .to_string()
            })
            .collect()
    }

    /// Walk every page of this listing at `max_results`, answering the ARNs in order of
    /// appearance. Every page is required to be a 200, and every token it hands back to be
    /// inside `NextToken`'s own constraints.
    async fn walk(&self, router: &MultiServiceRouter, max_results: usize) -> Vec<String> {
        let mut seen = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let params = match &token {
                Some(next) => format!("MaxResults={max_results}&NextToken={}", label(next)),
                None => format!("MaxResults={max_results}"),
            };
            let page = self.page(router, &params).await;
            assert_eq!(
                page.status,
                200,
                "case {} at MaxResults={max_results}: expected 200 while walking, got {} / {:?}",
                self.name,
                page.status,
                page.body
            );
            seen.extend(self.arns(&page));
            token = page.body["NextToken"].as_str().map(str::to_string);
            match &token {
                Some(next) => assert_next_token_shape(
                    &format!("{} at MaxResults={max_results}", self.name),
                    next,
                ),
                None => return seen,
            }
            assert!(
                seen.len() <= RECORDS * 4,
                "case {} at MaxResults={max_results}: the cursor never terminated, got {seen:?}",
                self.name
            );
        }
    }

    /// The first page of this listing at one record per page, with the cursor it hands back —
    /// the token every forged row below is built against.
    async fn first_page(&self, router: &MultiServiceRouter) -> (String, String) {
        let page = self.page(router, "MaxResults=1").await;
        assert_eq!(
            page.status, 200,
            "case {}: expected 200 for the first page, got {} / {:?}",
            self.name, page.status, page.body
        );
        let arns = self.arns(&page);
        assert_eq!(
            arns.len(),
            1,
            "case {}: MaxResults=1 must report exactly one record, got {arns:?}",
            self.name
        );
        let token = page.body["NextToken"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {}: expected a NextToken while records remain, got {:?}",
                    self.name, page.body
                )
            })
            .to_string();
        assert_next_token_shape(self.name, &token);
        (arns[0].clone(), token)
    }
}

/// Assert `token` is inside `NextToken`'s own constraints: its `@length(1, 1000)` and its
/// `@pattern` — groups of four characters from the base64url alphabet, then optionally two
/// characters and `==` or three and `=` (smithy_query: shape NextToken).
///
/// The member is what the caller has to hand the token back on, so a value outside these is a
/// page nothing can fetch.
fn assert_next_token_shape(case: &str, token: &str) {
    assert!(
        (NEXT_TOKEN_MIN_LENGTH..=NEXT_TOKEN_MAX_LENGTH).contains(&token.len()),
        "case {case:?}: an issued NextToken must be {NEXT_TOKEN_MIN_LENGTH}..\
         ={NEXT_TOKEN_MAX_LENGTH} characters, got {} ({token:?})",
        token.len()
    );
    let body = token.trim_end_matches('=');
    let padding = token.len() - body.len();
    assert!(
        body.chars()
            .all(|character| character.is_ascii_alphanumeric()
                || character == '-'
                || character == '_'),
        "case {case:?}: an issued NextToken is spelled in the base64url alphabet, got {token:?}"
    );
    assert!(
        matches!((body.len() % 4, padding), (0, 0) | (2, 2) | (3, 1)),
        "case {case:?}: an issued NextToken's final group must be four characters, or two or \
         three followed by its padding, got {token:?}"
    );
}

/// The wire rendering of `bytes` as a `NextToken` of this service: hex, with the padding that
/// keeps the value inside `NextToken`'s `@pattern` when the hex does not fill whole
/// four-character groups. A forged row is rendered this way so the boundary validator admits
/// it and the HANDLER is what refuses it.
fn wire_token(bytes: &[u8]) -> String {
    let encoded = ::hex::encode(bytes);
    if encoded.len().is_multiple_of(4) {
        encoded
    } else {
        format!("{encoded}==")
    }
}

/// The secret this store authenticates its own page cursors under, taken off the store the
/// router was built on — so a row can mint a token the way the service does and a row can
/// mint one the way another store would.
fn store_key(engine: &engine::InMemoryEngine) -> scep::state::PageTokenKey {
    let shared = scep::state::service_state(engine).expect("the service's own state");
    let store = shared.lock();
    store.page_token_key()
}

/// Both listings, each holding [`RECORDS`] records, on one router: three connectors in the
/// Region, and three challenges of the last of them.
async fn fixture() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>, Vec<Listing>) {
    let (router, engine) = new_router();
    let mut connectors = Vec::new();
    for index in 0..RECORDS {
        let created = harness::call(
            &router,
            REGION,
            "POST",
            "/connectors",
            Some(json!({ "CertificateAuthorityArn": CA_ARNS[index % CA_ARNS.len()] })),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "seeding connector {index}: expected 202 from CreateConnector, got {} / {:?}",
            created.status, created.body
        );
        connectors.push(created.text("ConnectorArn"));
    }

    // A challenge can only be minted for a connector that is serving, so the transition the
    // clock owes this one is made due rather than slept out.
    let connector = connectors.last().expect("at least one connector").clone();
    harness::release_pending(&engine, &connector);
    for index in 0..RECORDS {
        let created = harness::call(
            &router,
            REGION,
            "POST",
            "/challenges",
            Some(json!({ "ConnectorArn": connector })),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "seeding challenge {index}: expected 202 from CreateChallenge, got {} / {:?}",
            created.status, created.body
        );
    }

    let listings = vec![
        Listing {
            name: "ListConnectors",
            connector: None,
            items: "Connectors",
            scope: scep::state::cursor_scope_connectors(REGION),
        },
        Listing {
            name: "ListChallengeMetadata",
            connector: Some(connector.clone()),
            items: "Challenges",
            scope: scep::state::cursor_scope_challenges(&connector),
        },
    ];
    (router, engine, listings)
}

/// A value a caller assembled names no position in either listing, however exactly it has an
/// issued token's shape: each is refused with the modelled `ValidationException` and this
/// service's one sentence for that fault, and no page is cut for it.
#[tokio::test]
async fn a_page_cursor_is_only_a_position_when_this_store_authenticated_it() {
    let (router, engine, listings) = fixture().await;
    let key = store_key(&engine);
    // What another store's secret would be: a token minted under it has every property of an
    // issued one except the one that counts.
    let another_store = scep::state::PageTokenKey::new();

    let mut issued = Vec::new();
    for listing in &listings {
        issued.push(listing.first_page(&router).await);
    }

    for (index, listing) in listings.iter().enumerate() {
        let (resume_after, token) = issued[index].clone();
        // The cursor plaintext this listing really does authenticate for that position: the
        // digest of its scope, the separator, and the key the page ended on.
        let plaintext = format!(
            "{}\n{resume_after}",
            ::service_common::page_tokens::scope_digest(&listing.scope)
        );
        let minted = key.mint(&plaintext);
        let authenticator = scep::state::AUTHENTICATOR_BYTES;

        let mut first_byte_changed = minted.clone();
        first_byte_changed[0] ^= 0x01;
        let mut cursor_byte_changed = minted.clone();
        *cursor_byte_changed
            .last_mut()
            .expect("a minted token carries bytes") ^= 0x01;
        let sibling = issued[(index + 1) % listings.len()].1.clone();

        let rows: Vec<(String, String)> = vec![
            (
                "the self-describing plaintext this service once minted".to_string(),
                wire_token(
                    format!("{FORMER_CURSOR_PREFIX}{}\n{resume_after}", listing.scope).as_bytes(),
                ),
            ),
            (
                "this listing's own cursor with no authenticator ahead of it".to_string(),
                wire_token(plaintext.as_bytes()),
            ),
            (
                "an all-zero authenticator over this listing's own cursor".to_string(),
                wire_token(&[&vec![0_u8; authenticator][..], plaintext.as_bytes()].concat()),
            ),
            (
                "an all-ones authenticator over this listing's own cursor".to_string(),
                wire_token(&[&vec![0xff_u8; authenticator][..], plaintext.as_bytes()].concat()),
            ),
            (
                "the same cursor minted under another store's secret".to_string(),
                wire_token(&another_store.mint(&plaintext)),
            ),
            (
                "an issued token with a byte of its authenticator changed".to_string(),
                wire_token(&first_byte_changed),
            ),
            (
                "an issued token with a byte of its cursor changed".to_string(),
                wire_token(&cursor_byte_changed),
            ),
            (
                "an issued token with its last byte dropped".to_string(),
                wire_token(&minted[..minted.len() - 1]),
            ),
            (
                "an issued token with a byte appended".to_string(),
                wire_token(&[minted.as_slice(), b"x"].concat()),
            ),
            (
                "an authenticator and nothing behind it".to_string(),
                wire_token(&vec![0_u8; authenticator]),
            ),
            (
                "fewer bytes than an authenticator".to_string(),
                wire_token(&vec![0_u8; authenticator - 1]),
            ),
            (
                "the sibling listing's own issued token".to_string(),
                sibling,
            ),
            (
                "a value that is not this service's rendering at all".to_string(),
                "bm90LWEtY3Vyc29yLWF0LWFsbA==".to_string(),
            ),
        ];

        for (case, forged) in rows {
            let case = format!("{case} on {}", listing.name);
            assert_ne!(
                forged, token,
                "case {case:?}: the row must differ from the token this listing issued"
            );
            let answer = listing
                .page(&router, &format!("NextToken={}", label(&forged)))
                .await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected 400 ValidationException for a token this service did \
                 not issue, got {} / {:?} / {:?}",
                answer.status,
                answer.error_type,
                answer.body
            );
            assert_eq!(
                answer.message(),
                UNMINTED_TOKEN_MESSAGE,
                "case {case:?}: expected this service's one sentence for a token it did not \
                 issue, got {:?}",
                answer.body
            );
            assert!(
                answer.body.get(listing.items).is_none(),
                "case {case:?}: a refused cursor must cut no page, got {:?}",
                answer.body
            );
        }

        // The other side of the rule: the token this listing DID issue resumes it.
        let resumed = listing
            .page(&router, &format!("NextToken={}", label(&token)))
            .await;
        assert_eq!(
            resumed.status,
            200,
            "case {}: the token this listing issued must resume it, got {} / {:?}",
            listing.name,
            resumed.status,
            resumed.body
        );
        let reported = listing.arns(&resumed);
        assert!(
            reported.iter().all(|arn| arn.as_str() > resume_after.as_str()),
            "case {}: the page resumed from {resume_after:?} must report only records after \
             it, got {reported:?}",
            listing.name
        );
    }
}

/// An authenticated cursor still paginates: whatever the page size, the walk visits every
/// record of the listing exactly once and in key order, and ends.
#[tokio::test]
async fn an_authenticated_cursor_resumes_where_its_page_ended() {
    let (router, _engine, listings) = fixture().await;
    for listing in &listings {
        // The whole sequence, taken in one page, is the order every smaller page size has to
        // reproduce.
        let whole = listing.walk(&router, RECORDS).await;
        assert_eq!(
            whole.len(),
            RECORDS,
            "case {}: expected {RECORDS} records in one page, got {whole:?}",
            listing.name
        );
        let mut sorted = whole.clone();
        sorted.sort();
        assert_eq!(
            whole, sorted,
            "case {}: a listing reports its records in key order, got {whole:?}",
            listing.name
        );

        // Page sizes either side of the sequence's length: one record a page, two, exactly
        // the whole sequence, and one page bigger than it.
        for page_size in [1, 2, RECORDS, RECORDS + 1] {
            let paged = listing.walk(&router, page_size).await;
            assert_eq!(
                paged, whole,
                "case {} at MaxResults={page_size}: paging must visit every record exactly \
                 once and in the same order, got {paged:?}",
                listing.name
            );
        }
    }
}

/// One store's cursors are not another's: a token issued by one emulator's listing names no
/// position in the same listing of a second one, because the secret it was authenticated
/// under is the first store's alone.
#[tokio::test]
async fn a_cursor_of_another_store_names_no_position() {
    let (first_router, _first_engine, first_listings) = fixture().await;
    let (second_router, _second_engine, second_listings) = fixture().await;

    for (index, listing) in first_listings.iter().enumerate() {
        let (_, token) = listing.first_page(&first_router).await;
        let elsewhere = &second_listings[index];
        // The two stores hold the same KIND of records and this listing issues cursors under
        // the same scope spelling, so what refuses the token is the secret it was
        // authenticated under rather than anything about its shape.
        let answer = elsewhere
            .page(&second_router, &format!("NextToken={}", label(&token)))
            .await;
        assert_eq!(
            (answer.status, answer.error_type.as_str()),
            (400, "ValidationException"),
            "case {}: a token another store issued must be refused, got {} / {:?} / {:?}",
            elsewhere.name,
            answer.status,
            answer.error_type,
            answer.body
        );
        assert_eq!(
            answer.message(),
            UNMINTED_TOKEN_MESSAGE,
            "case {}: expected this service's one sentence for a token it did not issue, got \
             {:?}",
            elsewhere.name,
            answer.body
        );
    }
}
