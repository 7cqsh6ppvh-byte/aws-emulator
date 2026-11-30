// SPDX-License-Identifier: CC0-1.0

//! The extension catalog over the wire: what `ListExtensions` reports, and how it pages.
//!
//! The rules under test: a catalog item is built from the extension's LATEST release,
//! ordered numerically and not as text; a page is the server's own size, walks the catalog
//! in `ExtensionId` order and visits every extension exactly once; and a `nextToken` this
//! listing did not issue names no position in it, so it is refused rather than served from.

use serde_json::{json, Value};

use crate::harness::{
    call, create_profile, error_code, field_constraint, ACCOUNT, CACHE_EXTENSION, emulator,
    PARAMETERS_EXTENSION, SECRETS_EXTENSION,
};

/// Every id the seeded catalog publishes, in the order a listing walks them (`ExtensionId`
/// order), the latest release of each, and the instant that release was published.
///
/// Written out here from the catalog the store seeds, so a case asserts against a stated
/// expectation rather than against whatever the service answered. `aws:secretsmanager`
/// carries releases `1.0.0`, `1.2.0`, `1.10.1` and `2.0.0`, which is the row that pins the
/// NUMERIC ordering: `1.10.1` is a later release than `1.2.0`, and `2.0.0` later still.
///
/// The instants are epoch seconds, which is the form the protocol carries a timestamp in:
/// `1_791_936_000` is `2026-10-14T00:00:00Z`, `1_793_577_600` is `2026-11-02T00:00:00Z`
/// and `1_788_220_800` is `2026-09-01T00:00:00Z`.
const CATALOG: &[(&str, &str, &str, i64)] = &[
    (
        PARAMETERS_EXTENSION,
        "AWS Systems Manager Parameter Store",
        "2.1.0",
        1_791_936_000,
    ),
    (
        SECRETS_EXTENSION,
        "AWS Secrets Manager",
        "2.0.0",
        1_793_577_600,
    ),
    (CACHE_EXTENSION, "Local Cache", "0.9.0", 1_788_220_800),
];

/// The ids of a `ListExtensions` answer, in the order it returned them.
fn ids(body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| item["id"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn the_catalog_reports_the_latest_release_of_every_extension() {
    let router = emulator();
    let (status, listed) = call(&router, "GET", "/extensions", None).await;
    assert_eq!(status, 200, "list extensions: unexpected answer {listed}");

    let mut expected_ids: Vec<&str> = CATALOG.iter().map(|(id, _, _, _)| *id).collect();
    expected_ids.sort_unstable();
    assert_eq!(
        ids(&listed),
        expected_ids,
        "list extensions: the catalog is walked in id order, got {listed}"
    );

    for (id, display_name, latest, released_at) in CATALOG {
        let item = listed["items"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == json!(id)))
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            item["displayName"],
            json!(display_name),
            "case {id:?}: got {item}"
        );
        assert_eq!(
            item["version"],
            json!(latest),
            "case {id:?}: a listing reports the latest release, got {item}"
        );
        assert_eq!(
            item["arn"],
            json!(format!(
                "arn:aws:cloudextensions::{ACCOUNT}:extensions/{id}"
            )),
            "case {id:?}: an extension's ARN carries no region, got {item}"
        );
        assert_eq!(
            item["releasedAt"],
            json!(released_at),
            "case {id:?}: a listing reports the instant the latest release was \
             published, got {item}"
        );
        assert!(
            item["overview"].is_string() || item["overview"].is_null(),
            "case {id:?}: got {item}"
        );
    }
}

/// One page size a walk of the catalog is driven at.
struct PagingCase {
    case: &'static str,
    /// The `maxResults` the request asks for, or `None` to ask for nothing.
    max_results: Option<usize>,
    /// How many items the first page is expected to carry.
    first_page: usize,
}

/// A page carries at most as many items as the request asked for, the walk visits every
/// extension exactly once in id order, and only a page that is not the last carries a
/// `nextToken`.
#[tokio::test]
async fn a_catalog_walk_visits_every_extension_exactly_once() {
    let catalog_size = CATALOG.len();
    for PagingCase {
        case,
        max_results,
        first_page,
    } in [
        PagingCase {
            case: "one at a time",
            max_results: Some(1),
            first_page: 1,
        },
        PagingCase {
            case: "two at a time",
            max_results: Some(2),
            first_page: 2,
        },
        PagingCase {
            case: "the whole catalog in one page",
            max_results: Some(catalog_size),
            first_page: catalog_size,
        },
        PagingCase {
            case: "a page larger than the catalog",
            max_results: Some(catalog_size + 7),
            first_page: catalog_size,
        },
        PagingCase {
            case: "no page size at all",
            max_results: None,
            first_page: catalog_size,
        },
    ] {
        let router = emulator();
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut uri = "/extensions".to_string();
            let mut query: Vec<String> = Vec::new();
            if let Some(size) = max_results {
                query.push(format!("maxResults={size}"));
            }
            if let Some(token) = token.as_deref() {
                query.push(format!("nextToken={token}"));
            }
            if !query.is_empty() {
                uri = format!("{uri}?{}", query.join("&"));
            }
            let (status, page) = call(&router, "GET", &uri, None).await;
            assert_eq!(status, 200, "case {case:?}: page {pages} got {page}");
            let page_ids = ids(&page);
            if pages == 0 {
                assert_eq!(
                    page_ids.len(),
                    first_page,
                    "case {case:?}: the first page carries {first_page} items, got {page}"
                );
            }
            assert!(
                page_ids.len() <= max_results.unwrap_or(catalog_size),
                "case {case:?}: a page never carries more than was asked for, got {page}"
            );
            seen.extend(page_ids);
            pages += 1;
            assert!(
                pages <= catalog_size + 1,
                "case {case:?}: the walk must end, it has made {pages} pages"
            );
            match page["nextToken"].as_str() {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }

        let mut expected: Vec<String> =
            CATALOG.iter().map(|(id, _, _, _)| id.to_string()).collect();
        expected.sort_unstable();
        assert_eq!(
            seen, expected,
            "case {case:?}: the walk visits every extension exactly once, in id order"
        );
    }
}

/// One `nextToken` the listing did not issue.
struct TokenCase {
    case: &'static str,
    /// The token text, or `None` when the case takes a token from another listing.
    token: Option<&'static str>,
}

/// A continuation token is only meaningful to the listing that minted it, so one this
/// store did not issue for THIS listing is refused with the modelled `ValidationException`
/// naming `nextToken` — never served as some other page.
#[tokio::test]
async fn a_next_token_this_listing_did_not_issue_is_refused() {
    let router = emulator();
    // A token this store DID issue, for another listing — the case only an authenticated,
    // scoped cursor can tell from a token of this one. Two profiles, so the first page of
    // one is not the last.
    create_profile(&router, "token-donor").await;
    create_profile(&router, "token-donor-two").await;
    let (_, profiles) = call(&router, "GET", "/profiles?maxResults=1", None).await;
    let donated = profiles["nextToken"].as_str().map(str::to_string);
    assert!(
        donated.is_some(),
        "the donor listing must carry a token to replay, got {profiles}"
    );

    let mut cases: Vec<(String, String)> = Vec::new();
    for TokenCase { case, token } in [
        TokenCase {
            case: "a word a caller made up",
            token: Some("nextplease"),
        },
        TokenCase {
            case: "the id of an extension, spelled as the caller sees it",
            token: Some("aws_secretsmanager"),
        },
        TokenCase {
            case: "hexadecimal of the right alphabet but not this store's",
            token: Some(
                "00000000000000000000000000000000000000000000000000000000000000000000000000",
            ),
        },
        TokenCase {
            case: "one character",
            token: Some("a"),
        },
    ] {
        if let Some(token) = token {
            cases.push((case.to_string(), token.to_string()));
        }
    }
    // The catalog listing's own token, with one character changed: the authenticator must
    // refuse it.
    let (_, first_page) = call(&router, "GET", "/extensions?maxResults=1", None).await;
    let issued = first_page["nextToken"]
        .as_str()
        .expect("a first page of one item carries a token")
        .to_string();
    let mut tampered = issued.clone();
    tampered.replace_range(0..1, if issued.starts_with('a') { "b" } else { "a" });
    cases.push(("a token of this listing with a byte changed".to_string(), tampered));
    if let Some(donated) = donated {
        cases.push(("a token another listing of this store issued".to_string(), donated));
    }

    for (case, token) in cases {
        let (status, refused) =
            call(&router, "GET", &format!("/extensions?nextToken={token}"), None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: got {refused}"
        );
        assert_eq!(
            refused["reason"],
            json!("FIELD_VALIDATION_FAILED"),
            "case {case:?}: got {refused}"
        );
        let (field, constraint) = field_constraint(&refused)
            .unwrap_or_else(|| panic!("case {case:?}: no fieldConstraint in {refused}"));
        assert_eq!(field, "nextToken", "case {case:?}: got {refused}");
        assert!(
            !constraint.is_empty(),
            "case {case:?}: the refusal states the requirement, got {refused}"
        );
        // A token of one character is inside the refusal's own words by chance, so the
        // echo check below applies to the values long enough for it to mean anything.
        assert!(
            token.len() <= 4 || !refused.to_string().contains(&token),
            "case {case:?}: the refusal must not echo the token, got {refused}"
        );
    }

    // The token the listing DID issue still resumes it.
    let (status, resumed) = call(
        &router,
        "GET",
        &format!("/extensions?nextToken={issued}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "the issued token resumes the walk, got {resumed}");
}
