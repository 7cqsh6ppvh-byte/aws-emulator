// SPDX-License-Identifier: CC0-1.0

//! Every OTHER address a catalog record publishes for a client to dereference, end to end: the
//! documentation and other links of a `Resource`, the forms of a `SellerEngagement`, the image
//! and video of a `PromotionalMedia`, a listing's `integrationGuide`, the document of a
//! `LegalTerm`, and the case study resource, trust center portal, trust center documents and
//! certification marks of a listing's attributes.
//!
//! The rule under test: a member whose value is an address a client DEREFERENCES is published
//! on the scheme and authority the ANSWERING REQUEST ARRIVED ON — the one authority known to
//! reach this process — and this emulator serves that address itself. An address published on
//! anything else (a host reserved for documentation examples, a host of AWS's own, any host
//! this process does not answer on) is one a client can render but never fetch, so the round
//! trip fails for what was announced rather than for how it is routed.
//!
//! [`crate::listing_media_addresses`] pins that rule for the two addresses a record's media
//! already followed it on (its logo thumbnail and the reviews page of a review source) and
//! [`crate::drilldown_reachable_addresses`] for the drill-down's SaaS pages; this suite pins it
//! for every REMAINING published member of this service, across the operations that report one
//! — `SearchListings`, `GetListing`, `GetProduct`, `ListListingAttributes` and `GetOfferTerms`
//! — and pins that only an address this service PUBLISHED is served at all.
//!
//! Every request goes through the `MultiServiceRouter`, and each published address is fetched
//! the way a browser holding one does: anonymously, over the path alone.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_marketplacediscovery_awsmarketplacediscovery::state::{
    catalog_page_path, CatalogPageKind,
};

use crate::announced_address_authority::dialled_at;
use crate::catalog_drilldown::{array, ok, text};
use crate::listing_media_addresses::{fetch, router_served_at, PNG_SIGNATURE, UNSERVED_HOSTS};

/// The base this emulator is SERVED at in every row below: the socket it accepts requests on
/// directly, which the rows reach it through something else than.
const SERVED_BASE: &str = "https://127.0.0.1:9297";

/// The largest page `SearchListingsInput$maxResults` admits (`@range 1..100`).
const MAX_PAGE: u64 = 100;

/// How many listings the round trips below are run over: enough to span the catalog's tiers
/// (its hand-written records come first in listing-id order, its derived ones after) while
/// keeping the number of fetches bounded.
const SAMPLED_LISTINGS: usize = 6;

/// Every attribute type `ListListingAttributes` pages over, which is what makes the attribute
/// addresses of a listing reachable in one call.
///
/// Source: the `ListingAttributeType` enum
/// (`smithy_query(query="shape",shape="ListingAttributeType")`), as
/// `tests/all/listing_attributes.rs` reads it off the model.
const ATTRIBUTE_TYPES: [&str; 8] = [
    "CASE_STUDY",
    "SPECIALIZATION_DETAIL",
    "TRUST_CENTER_SOURCE",
    "TRUST_CENTER_CERTIFICATION",
    "TRUST_CENTER_DOCUMENT",
    "TRUST_CENTER_CONTROL",
    "TRUST_CENTER_FAQ",
    "TRUST_CENTER_UPDATE",
];

/// One member a client dereferences: where it was read, the address it carries, whether that
/// address names an image, and the catalog record the page it names belongs to — `None` for a
/// page a seller publishes for all of its listings at once (its trust center and the documents
/// in it), which names whichever of them the catalog holds first.
struct Published {
    member: String,
    url: String,
    image: bool,
    record: Option<String>,
}

/// Whether an address names an image rather than a document page, which is what a client
/// branches on to render it.
fn names_an_image(url: &str) -> bool {
    url.ends_with("/image.png")
}

/// Every address `body` publishes in the members a listing or product detail read carries:
/// the links of its resources, the forms of its seller engagements, its promotional media and
/// (for a listing) its integration guide.
fn record_addresses(operation: &str, record: &str, body: &Value) -> Vec<Published> {
    let mut found: Vec<Published> = Vec::new();
    let mut push = |member: String, url: &str| {
        found.push(Published {
            member,
            url: url.to_string(),
            image: names_an_image(url),
            record: Some(record.to_string()),
        });
    };
    for resource in array(body, "resources") {
        // Only a `LINK` resource carries an address; `EMAIL`, `PHONE_NUMBER` and `OTHER` are
        // content of the record a client renders.
        if text(&resource, "contentType") == "LINK" {
            push(
                format!("{operation} resources {}", text(&resource, "displayName")),
                &text(&resource, "value"),
            );
        }
    }
    for engagement in array(body, "sellerEngagements") {
        push(
            format!(
                "{operation} sellerEngagements {}",
                text(&engagement, "engagementType")
            ),
            &text(&engagement, "value"),
        );
    }
    for medium in array(body, "promotionalMedia") {
        if let Some(image) = medium.get("embeddedImage") {
            push(
                format!("{operation} promotionalMedia image {}", text(image, "title")),
                &text(image, "url"),
            );
        }
        if let Some(video) = medium.get("embeddedVideo") {
            for member in ["url", "preview", "thumbnail"] {
                push(
                    format!(
                        "{operation} promotionalMedia video {} {member}",
                        text(video, "title")
                    ),
                    &text(video, member),
                );
            }
        }
    }
    if let Some(guide) = body.get("integrationGuide").and_then(Value::as_str) {
        push(format!("{operation} integrationGuide"), guide);
    }
    found
}

/// Every address the attributes of one listing publish: a case study's resource, the trust
/// center's portal, each document in it and the mark of each certification it names.
fn attribute_addresses(listing_id: &str, body: &Value) -> Vec<Published> {
    let mut found: Vec<Published> = Vec::new();
    for result in array(body, "listingAttributes") {
        if let Some(case_study) = result.get("caseStudy") {
            for resource in array(case_study, "resources") {
                let url = text(&resource, "value");
                found.push(Published {
                    member: format!(
                        "ListListingAttributes caseStudy {}",
                        text(case_study, "caseStudyId")
                    ),
                    image: names_an_image(&url),
                    url,
                    record: Some(listing_id.to_string()),
                });
            }
        }
        // The trust center is the PUBLISHER's, one portal for every listing of that seller, so
        // the page it is read at names whichever of them the catalog holds first.
        for (member, holder, value) in [
            ("trustCenterSource", "trustCenterSource", "value"),
            ("trustCenterDocument", "trustCenterDocument", "value"),
            (
                "trustCenterCertification",
                "trustCenterCertification",
                "logoUrl",
            ),
        ] {
            let Some(attribute) = result.get(holder) else {
                continue;
            };
            let url = text(attribute, value);
            found.push(Published {
                member: format!("ListListingAttributes {member} {value}"),
                image: names_an_image(&url),
                url,
                record: None,
            });
        }
    }
    found
}

/// Every address a listing summary publishes beside its logo and its reviews page: the forms of
/// its seller engagements and the addresses its trust center summary names.
fn summary_addresses(listing_id: &str, summary: &Value) -> Vec<Published> {
    let mut found: Vec<Published> = Vec::new();
    for engagement in array(summary, "sellerEngagements") {
        let url = text(&engagement, "value");
        found.push(Published {
            member: format!(
                "SearchListings sellerEngagements {}",
                text(&engagement, "engagementType")
            ),
            image: names_an_image(&url),
            url,
            record: Some(listing_id.to_string()),
        });
    }
    let Some(trust_center) = summary.get("trustCenterSummary") else {
        return found;
    };
    for source in array(trust_center, "sourceSummaries") {
        let url = text(&source, "value");
        found.push(Published {
            member: "SearchListings trustCenterSummary sourceSummaries value".to_string(),
            image: names_an_image(&url),
            url,
            record: None,
        });
    }
    for certification in array(trust_center, "certificationSummaries") {
        let url = text(&certification, "logoUrl");
        found.push(Published {
            member: "SearchListings trustCenterSummary certificationSummaries logoUrl".to_string(),
            image: names_an_image(&url),
            url,
            record: None,
        });
    }
    found
}

/// RULE for one address: it is a `URL` of the shape the model declares, published on
/// `expected_base` and on no host this emulator does not answer on, and this emulator serves it
/// there — as an image where the address names one, and otherwise as a page restating the
/// record that publishes it.
async fn assert_published_and_served(
    router: &MultiServiceRouter,
    case: &str,
    expected_base: &str,
    published: &Published,
) {
    let Published {
        member,
        url,
        image,
        record,
    } = published;
    assert!(
        url.starts_with(&format!("{expected_base}/")),
        "case {case} {member}: expected the address published on {expected_base:?}, got {url:?}"
    );
    assert!(
        (url.starts_with("https://") || url.starts_with("http://")) && (1..=2048).contains(&url.len()),
        "case {case} {member}: a published address must be a URL of 1..2048 characters matching \
         ^https?://.*$, got {url:?} ({} characters)",
        url.len()
    );
    for host in UNSERVED_HOSTS {
        assert!(
            !url.contains(host),
            "case {case} {member}: a published address must name no host this emulator does not \
             serve, got {url:?}"
        );
    }

    let fetched = fetch(router, "GET", url).await;
    assert_eq!(
        fetched.status, 200,
        "case {case} {member}: expected the address announced at {url:?} to be served on that \
         authority, got {} ({:?})",
        fetched.status,
        fetched.as_text()
    );
    if *image {
        assert_eq!(
            fetched.content_type, "image/png",
            "case {case} {member}: expected the image served as a PNG, got {:?}",
            fetched.content_type
        );
        assert!(
            fetched.body.starts_with(&PNG_SIGNATURE),
            "case {case} {member}: expected PNG bytes at {url:?}, got {} bytes",
            fetched.body.len()
        );
        return;
    }
    assert!(
        fetched.content_type.starts_with("text/html"),
        "case {case} {member}: expected a page a client can open at {url:?}, got content type {:?}",
        fetched.content_type
    );
    let document = fetched.as_text();
    assert!(
        document.contains("Catalog record"),
        "case {case} {member}: expected the page at {url:?} to restate the record it belongs to, \
         got {document:?}"
    );
    if let Some(record) = record {
        assert!(
            document.contains(record),
            "case {case} {member}: expected the page at {url:?} to name the record {record:?} \
             that publishes it, got {document:?}"
        );
    }

    // What a client asks when it only wants to know the document is there.
    let head = fetch(router, "HEAD", url).await;
    assert_eq!(
        (head.status, head.body.is_empty()),
        (200, true),
        "case {case} {member}: expected a HEAD of {url:?} to answer 200 with no body, got {} ({} \
         bytes)",
        head.status,
        head.body.len()
    );
}

/// One row: the authority a client dialled, and the base every address of the response it gets
/// has to be published on.
struct Row {
    case: &'static str,
    dialled: &'static str,
    expected_base: &'static str,
}

/// The rows, differing along what the rule generalises over: the kind of authority the client
/// dialled — this process's own served socket, a loopback literal and a loopback NAME on a port
/// it is not served on (the front door a published container port or a forwarding proxy
/// presents), a bracketed IPv6 literal on such a port, and a host AWS publishes its own service
/// endpoints at, which cannot lead a fetch back here.
const ROWS: [Row; 5] = [
    Row {
        case: "the socket this process is served on",
        dialled: "127.0.0.1:9297",
        expected_base: "https://127.0.0.1:9297",
    },
    Row {
        case: "a front door on a port this process is not served on",
        dialled: "127.0.0.1:38377",
        expected_base: "https://127.0.0.1:38377",
    },
    Row {
        case: "a loopback name on such a port",
        dialled: "localhost:41655",
        expected_base: "https://localhost:41655",
    },
    Row {
        case: "a bracketed IPv6 literal on such a port",
        dialled: "[::1]:9443",
        expected_base: "https://[::1]:9443",
    },
    Row {
        case: "one of AWS's own endpoint hosts",
        dialled: "discovery-marketplace.us-east-1.amazonaws.com",
        expected_base: SERVED_BASE,
    },
];

/// RULE: every document and image a detail read publishes is announced on the authority the
/// answering request arrived on, and is served there.
///
/// Rows: [`ROWS`], each walked through `SearchListings` -> `GetListing` -> `GetProduct` ->
/// `ListListingAttributes` -> `GetOfferTerms` over one listing, so every published member of
/// the flow is covered on every kind of authority a client can reach this emulator at.
#[tokio::test]
async fn every_published_catalog_page_is_announced_where_the_request_arrived_and_served_there() {
    let router = router_served_at(SERVED_BASE);

    for Row {
        case,
        dialled,
        expected_base,
    } in ROWS
    {
        let page = dialled_at(
            &router,
            dialled,
            "searchListings",
            &json!({ "maxResults": MAX_PAGE }),
        )
        .await;
        let summaries = array(&page, "listingSummaries");
        let summary = summaries
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the seeded catalog must hold listings"));
        let listing_id = text(&summary, "listingId");

        let mut announced = summary_addresses(&listing_id, &summary);

        let listing = dialled_at(
            &router,
            dialled,
            "getListing",
            &json!({ "listingId": listing_id.clone() }),
        )
        .await;
        announced.extend(record_addresses("GetListing", &listing_id, &listing));

        let attributes = dialled_at(
            &router,
            dialled,
            "listListingAttributes",
            &json!({ "listingId": listing_id.clone(), "attributeTypes": ATTRIBUTE_TYPES,
                     "maxResults": 50 }),
        )
        .await;
        announced.extend(attribute_addresses(&listing_id, &attributes));

        let mut products = 0_usize;
        let mut offers = 0_usize;
        for entity in array(&listing, "associatedEntities") {
            if let Some(product) = entity.get("product") {
                let product_id = text(product, "productId");
                let detail = dialled_at(
                    &router,
                    dialled,
                    "getProduct",
                    &json!({ "productId": product_id.clone() }),
                )
                .await;
                announced.extend(record_addresses("GetProduct", &product_id, &detail));
                products += 1;
            }
            if let Some(offer) = entity.get("offer") {
                let offer_id = text(offer, "offerId");
                let terms = dialled_at(
                    &router,
                    dialled,
                    "getOfferTerms",
                    &json!({ "offerId": offer_id.clone(), "maxResults": 20 }),
                )
                .await;
                for term in array(&terms, "offerTerms") {
                    let Some(legal) = term.get("legalTerm") else {
                        continue;
                    };
                    for document in array(legal, "documents") {
                        let url = text(&document, "url");
                        announced.push(Published {
                            member: format!("GetOfferTerms legalTerm {}", text(&document, "type")),
                            image: names_an_image(&url),
                            url,
                            record: Some(offer_id.clone()),
                        });
                    }
                }
                offers += 1;
            }
        }
        assert!(
            products > 0 && offers > 0,
            "case {case:?} ({listing_id}): a catalog listing must associate a product and an \
             offer, got {products} products and {offers} offers"
        );

        let mut authorities: BTreeSet<String> = BTreeSet::new();
        for published in &announced {
            assert_published_and_served(&router, case, expected_base, published).await;
            let authority = published
                .url
                .split_once("://")
                .map(|(_scheme, rest)| rest.split('/').next().unwrap_or_default().to_string())
                .unwrap_or_default();
            authorities.insert(authority);
        }
        // Enough members to cover every kind of address of the walk: the resource link, two
        // engagement forms on the listing and on each product, the promotional media, the
        // attribute pages and the agreement document.
        assert!(
            announced.len() > 8,
            "case {case:?} ({listing_id}): the walk must cover the pages the flow publishes, got \
             {} addresses",
            announced.len()
        );
        assert_eq!(
            authorities.len(),
            1,
            "case {case:?}: every address of one walk is published on the single authority the \
             requests arrived on, got {authorities:?}"
        );
    }
}

/// RULE: the rule holds for every record of the catalog and not only for the one the flow
/// arrives at first — each record publishes its OWN pages, and each is served.
///
/// Rows: a sample of listings spanning the catalog's tiers, with the products each associates.
#[tokio::test]
async fn every_sampled_record_publishes_its_own_pages_and_each_is_served() {
    let router = router_served_at(SERVED_BASE);
    let page = ok(&router, "searchListings", &json!({ "maxResults": MAX_PAGE })).await;
    let summaries = array(&page, "listingSummaries");
    assert!(
        summaries.len() > SAMPLED_LISTINGS,
        "case setup: the seeded catalog must hold more listings than the sample, got {}",
        summaries.len()
    );
    let sampled: Vec<Value> = summaries
        .iter()
        .step_by(summaries.len() / SAMPLED_LISTINGS)
        .cloned()
        .collect();

    let mut addresses: BTreeSet<String> = BTreeSet::new();
    for summary in sampled {
        let listing_id = text(&summary, "listingId");
        let listing = ok(
            &router,
            "getListing",
            &json!({ "listingId": listing_id.clone() }),
        )
        .await;
        let mut announced = record_addresses("GetListing", &listing_id, &listing);
        for entity in array(&listing, "associatedEntities") {
            let Some(product) = entity.get("product") else {
                continue;
            };
            let product_id = text(product, "productId");
            let detail = ok(
                &router,
                "getProduct",
                &json!({ "productId": product_id.clone() }),
            )
            .await;
            announced.extend(record_addresses("GetProduct", &product_id, &detail));
        }
        assert!(
            announced.len() > 2,
            "case {listing_id}: a record publishes its documentation and its engagement forms, \
             got {} addresses",
            announced.len()
        );
        for published in &announced {
            assert_published_and_served(&router, &listing_id, SERVED_BASE, published).await;
            addresses.insert(published.url.clone());
        }
    }
    assert!(
        addresses.len() > SAMPLED_LISTINGS * 3,
        "case the sampled records: each record publishes pages of its own, got {} distinct \
         addresses",
        addresses.len()
    );
}

/// RULE: only an address this service PUBLISHED is served. A page no record of the catalog
/// names, a path a caller assembled out of the plane's layout and a record id, an address
/// whose authenticator this process did not mint, the other representation of a real page and
/// a method that is not a fetch are all answered as nothing — and no such answer restates a
/// record.
#[tokio::test]
async fn only_a_published_catalog_page_is_served() {
    let router = router_served_at(SERVED_BASE);
    let page = ok(&router, "searchListings", &json!({ "maxResults": 1 })).await;
    let summary = array(&page, "listingSummaries").remove(0);
    let listing_id = text(&summary, "listingId");
    let listing = ok(
        &router,
        "getListing",
        &json!({ "listingId": listing_id.clone() }),
    )
    .await;
    let published = record_addresses("GetListing", &listing_id, &listing);
    let documentation = published
        .iter()
        .find(|published| !published.image)
        .unwrap_or_else(|| panic!("case setup: {listing_id} must publish a document page"));
    let url = documentation.url.clone();

    // One row per way an address can fail to name a page this service published.
    let cases: Vec<(&str, String)> = vec![
        (
            "a record this catalog holds no page for",
            format!(
                "{SERVED_BASE}{}",
                catalog_page_path(CatalogPageKind::Documentation, "l-9999-no-such-listing")
            ),
        ),
        (
            "a kind the record publishes no page of",
            format!(
                "{SERVED_BASE}{}",
                catalog_page_path(CatalogPageKind::TrustCenterDocument, &listing_id)
            ),
        ),
        (
            "an authenticator this process did not mint",
            url.replace("/document.html", "x/document.html"),
        ),
        (
            "the other representation of a real page",
            url.replace("/document.html", "/image.png"),
        ),
        (
            "a path below the page, which is one document",
            format!("{url}/section"),
        ),
    ];
    for (case, address) in cases {
        let fetched = fetch(&router, "GET", &address).await;
        assert_ne!(
            fetched.status, 200,
            "case {case}: {address:?} names no page this service published, got {} ({:?})",
            fetched.status,
            fetched.as_text()
        );
        assert!(
            !fetched.as_text().contains(&listing_id),
            "case {case}: an answer for {address:?} must restate no record, got {:?}",
            fetched.as_text()
        );
    }

    let posted = fetch(&router, "POST", &url).await;
    assert_ne!(
        posted.status, 200,
        "case POST of a published page address: expected it not to be served, got {} ({:?})",
        posted.status,
        posted.as_text()
    );

    // And the address this service DID publish is still served, so the answers above are the
    // shape of the address rather than the route being unreachable.
    let document = fetch(&router, "GET", &url).await;
    assert_eq!(
        document.status, 200,
        "case the published address {url:?}: expected it to be served here, got {}",
        document.status
    );
}
