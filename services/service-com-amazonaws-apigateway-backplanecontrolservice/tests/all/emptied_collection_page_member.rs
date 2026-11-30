// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a `position`/`limit` collection of this service answers when
//! the collection holds no element.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. [`Gateway`], `create_api` and
//! `string_member` are this crate's one wire-test harness, reused from
//! `rest_api_lifecycle`; a domain name comes through `domain_name_collection`, a deployed
//! stage through `base_path_mapping`, a snapshot through `documentation_versions` and a
//! VPC link through `vpc_links`, so every element a row creates is created through its own
//! API.
//!
//! The rule, asserted over a TABLE of collections rather than one listing: a collection
//! emptied of its last element answers exactly the body its own listing answers an empty page
//! with ([`empty_page_body_of`], this crate's one reading of an empty page) — the page member
//! (`item` on the wire) PRESENT and empty for every listing of this service but one, the base
//! path mappings of a custom domain name, whose empty page is the bare object instead — and
//! with neither a cursor nor a page-size echo beside it in either case.
//! The DEPLOYMENTS collection is asserted the same way by
//! `crate::deployment_collection`, which owns it.
//!
//! Each row reaches the empty collection by DELETING the one element it created, not by
//! never creating one, so what is asserted is the answer a collection makes once it is
//! emptied — the state a client reaches by cleaning up after itself — and the rows span
//! the account's own collections, an API's children and a domain name's mappings.

use serde_json::{json, Value};

use crate::base_path_mapping::deployed_api;
use crate::documentation_versions::create_version;
use crate::domain_name_collection::created_domain;
use crate::rest_api_lifecycle::{create_api, string_member, Gateway};
use crate::vpc_links::{create_vpc_link, target_arn};

/// Every collection this suite empties, named by the operation that lists it. Two of
/// them — `GetDocumentationVersions` and `GetVpcLinks` — are API-scoped and account-level
/// respectively; `GetBasePathMappings` hangs off a domain name and is the row whose empty
/// page withholds its member. The deployments collection is not among them:
/// `crate::deployment_collection` asserts its emptied answer instead.
const COLLECTIONS: &[&str] = &[
    "GetRestApis",
    "GetApiKeys",
    "GetUsagePlans",
    "GetClientCertificates",
    "GetVpcLinks",
    "GetDocumentationVersions",
    "GetBasePathMappings",
];

/// A POST of `request` to `uri`, asserting `expected`, and answering the created record.
///
/// `pub(crate)` so the sibling `collection_empty_page_member` suite, which this one splits
/// the collections of the rule with, drives its creates through the same spelling rather
/// than keeping a second copy.
pub(crate) async fn created(
    gateway: &Gateway,
    uri: &str,
    request: Value,
    expected: u16,
    case: &str,
) -> Value {
    let answer = gateway.call("POST", uri, Some(request)).await;
    assert_eq!(
        answer.status, expected,
        "case {case}: expected {expected} from the create, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body
}

/// A DELETE of `uri`, asserting the 202 every delete of this service answers.
///
/// `pub(crate)` for the reason [`created`] is.
pub(crate) async fn deleted(gateway: &Gateway, uri: &str, case: &str) {
    let answer = gateway.call("DELETE", uri, None).await;
    assert_eq!(
        answer.status, 202,
        "case {case}: expected 202 from the delete, got {} with {:?}",
        answer.status, answer.body
    );
}

/// Create exactly one element of `collection` on a fresh emulator, delete it again, and
/// answer the URI the now-empty collection is listed through.
async fn emptied(gateway: &Gateway, collection: &str) -> String {
    match collection {
        "GetRestApis" => {
            let (api, _root) = create_api(gateway, "emptied-api").await;
            deleted(gateway, &format!("/restapis/{api}"), collection).await;
            "/restapis".to_string()
        }
        "GetApiKeys" => {
            let key = created(
                gateway,
                "/apikeys",
                json!({ "name": "emptied-key" }),
                201,
                collection,
            )
            .await;
            let id = string_member(&key, "id", collection);
            deleted(gateway, &format!("/apikeys/{id}"), collection).await;
            "/apikeys".to_string()
        }
        "GetUsagePlans" => {
            let plan = created(
                gateway,
                "/usageplans",
                json!({ "name": "emptied-plan" }),
                201,
                collection,
            )
            .await;
            let id = string_member(&plan, "id", collection);
            deleted(gateway, &format!("/usageplans/{id}"), collection).await;
            "/usageplans".to_string()
        }
        "GetClientCertificates" => {
            let certificate = created(gateway, "/clientcertificates", json!({}), 201, collection)
                .await;
            let id = string_member(&certificate, "clientCertificateId", collection);
            deleted(gateway, &format!("/clientcertificates/{id}"), collection).await;
            "/clientcertificates".to_string()
        }
        "GetVpcLinks" => {
            let answer = create_vpc_link(
                gateway,
                json!({ "name": "emptied-link", "targetArns": [target_arn(0)] }),
            )
            .await;
            assert_eq!(
                answer.status, 202,
                "case {collection}: expected 202 from CreateVpcLink, got {} with {:?}",
                answer.status, answer.body
            );
            let id = string_member(&answer.body, "id", collection);
            deleted(gateway, &format!("/vpclinks/{id}"), collection).await;
            "/vpclinks".to_string()
        }
        "GetDocumentationVersions" => {
            let (api, _root) = create_api(gateway, "emptied-versions").await;
            let answer = create_version(gateway, &api, json!({ "documentationVersion": "v1" })).await;
            assert_eq!(
                answer.status, 201,
                "case {collection}: expected 201 from CreateDocumentationVersion, got {} \
                 with {:?}",
                answer.status, answer.body
            );
            deleted(
                gateway,
                &format!("/restapis/{api}/documentation/versions/v1"),
                collection,
            )
            .await;
            format!("/restapis/{api}/documentation/versions")
        }
        "GetBasePathMappings" => {
            let (api, stage) = deployed_api(gateway, "emptied-mappings", "prod").await;
            let domain_name = "emptied-mappings.example.com";
            created_domain(gateway, domain_name, json!({})).await;
            created(
                gateway,
                &format!("/domainnames/{domain_name}/basepathmappings"),
                json!({ "basePath": "v1", "restApiId": api, "stage": stage }),
                201,
                collection,
            )
            .await;
            deleted(
                gateway,
                &format!("/domainnames/{domain_name}/basepathmappings/v1"),
                collection,
            )
            .await;
            format!("/domainnames/{domain_name}/basepathmappings")
        }
        other => panic!("case {other}: this suite empties no such collection"),
    }
}

/// The whole body a `position`/`limit` listing of this service answers once its page holds no
/// element, for the listings that report an empty page with the member PRESENT and empty —
/// "the current page of elements from this collection" is a list a client counts, and a page of
/// nothing is a list of nothing — and nothing beside it, no cursor and no page-size echo,
/// because a page of nothing carries on nowhere.
///
/// How the page came to hold nothing never changes the body. WHICH listing it is does, for the
/// one listing of this service whose own answer withholds the member: read an empty page
/// through [`empty_page_body_of`], which answers this body for every other listing.
///
/// `pub(crate)` so every suite of this crate that reads an empty page reads the same spelling.
pub(crate) fn empty_page_body() -> Value {
    json!({ "item": [] })
}

/// The listings of this service whose empty page WITHHOLDS its collection member, so that
/// their empty answer is the bare object rather than a present empty list.
///
/// One listing: the base path mappings of one custom domain name, which is what API Gateway
/// itself answers for a domain name that carries no mapping. Every other listing of this
/// service answers [`empty_page_body`].
pub(crate) const LISTINGS_WITHHOLDING_AN_EMPTY_PAGE: &[&str] = &["GetBasePathMappings"];

/// The whole body the listing named `listing` answers once its page holds no element: the
/// bare object for a listing whose empty page withholds its collection member
/// ([`LISTINGS_WITHHOLDING_AN_EMPTY_PAGE`]), and [`empty_page_body`] for every other.
///
/// Neither carries anything beside the page member — no cursor and no page-size echo, because
/// a page of nothing carries on nowhere. `pub(crate)` so every suite of this crate that reads
/// an empty page reads it through the one spelling, whichever listing it is reading.
pub(crate) fn empty_page_body_of(listing: &str) -> Value {
    if LISTINGS_WITHHOLDING_AN_EMPTY_PAGE.contains(&listing) {
        json!({})
    } else {
        empty_page_body()
    }
}

#[tokio::test]
async fn an_emptied_collection_reports_the_page_member_its_listing_answers() {
    for collection in COLLECTIONS {
        let gateway = Gateway::new();
        let uri = emptied(&gateway, collection).await;
        let case = format!("{collection}(emptied)");

        let answer = gateway.call("GET", &uri, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        // The envelope this collection answers an emptied page with, and nothing beside it:
        // the page holds no element, so it carries on at no cursor and echoes no page size.
        let expected = empty_page_body_of(collection);
        assert_eq!(
            answer.body, expected,
            "case {case}: expected {expected:?}, got {:?}",
            answer.body
        );
    }
}

#[tokio::test]
async fn an_emptied_collection_asked_for_a_page_size_reports_the_same_answer() {
    // The page sizes a request may ask of a collection: the smallest, the documented
    // default and the published maximum — "The maximum number of returned results per
    // page. The default value is 25 and the maximum value is 500"
    // (`smithy_query(query="doc", shape="GetVpcLinksRequest", member="limit")`, the same
    // sentence every paginated `limit` member of this service carries). The page a request
    // asks for cannot be filled by a collection that holds nothing, so the answer is the
    // same empty one whatever size it asked for.
    for collection in COLLECTIONS {
        for size in [1, 25, 500] {
            let gateway = Gateway::new();
            let uri = emptied(&gateway, collection).await;
            let case = format!("{collection}(emptied, limit={size})");

            let answer = gateway.call("GET", &format!("{uri}?limit={size}"), None).await;
            assert_eq!(
                answer.status, 200,
                "case {case}: expected 200, got {} with {:?}",
                answer.status, answer.body
            );
            let expected = empty_page_body_of(collection);
            assert_eq!(
                answer.body, expected,
                "case {case}: expected the same {expected:?}, got {:?}",
                answer.body
            );
        }
    }
}
