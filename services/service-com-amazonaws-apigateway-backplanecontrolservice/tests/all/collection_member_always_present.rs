// SPDX-License-Identifier: CC0-1.0

//! The COLLECTION MEMBER of every collection read of this service: the member IS the
//! collection, so it is always there for a client to read.
//!
//! RULE: a collection read of this service answers its collection member PRESENT — a list a
//! client counts — whatever the collection holds, so a page holding no element is the EMPTY
//! list rather than an answer missing the member ("The current page of elements from this
//! collection", `smithy_query(query="doc", shape="BasePathMappings", member="items")`, the
//! sentence every page member of this service carries). A client that reads the member
//! unconditionally — `resp["items"]`, a teardown loop over it, a paginator walking it — therefore
//! reads "nothing is listed" rather than failing on a key that is not there.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the multi-service
//! router into the mounted service — so what is asserted is what an SDK client sees, not what a
//! handler returns. [`Gateway`], `create_api` and `string_member` are this crate's one wire-test
//! harness; `created_domain` is the domain-name suite's spelling of that create and
//! `create_mapping` / `deployed_api` the base-path-mapping suite's, so every record a row needs is
//! created through its own API.
//!
//! The first test reads the member over the base path mappings of one custom domain name at every
//! count the collection passes through, crossed with every page size and every cursor the
//! sequence holds; the second reads it once for EVERY collection this service publishes, so the
//! rule is the service's rather than one listing's.

use serde_json::{json, Value};

use crate::base_path_mapping::{create_mapping, deployed_api};
use crate::domain_name_collection::created_domain;
use crate::emptied_collection_page_member::deleted;
use crate::rest_api_lifecycle::{create_api, string_member, Gateway};

/// The page sizes a read asks a collection for: none at all, the smallest a page may be, the
/// documented default and the published maximum ("The maximum number of returned results per
/// page. The default value is 25 and the maximum value is 500",
/// `smithy_query(query="doc", shape="GetBasePathMappingsRequest", member="limit")`).
const PAGE_SIZES: [&str; 4] = ["", "limit=1", "limit=25", "limit=500"];

/// The wire name of the collection member of every paginated listing of this service: the
/// `jsonName` the model gives `items` (and the member `GetStages` names `item` outright).
const PAGE_MEMBER: &str = "item";

/// The base paths a row maps, in creation order: a plain one, one carrying a digit, one that
/// extends another, and the documented `(none)` a request spells by naming no `basePath` at all.
const BASE_PATHS: [&str; 4] = ["orders", "v2", "v2x", "(none)"];

/// The list the collection member of `body` carries, or a panic naming the case when the member
/// is absent or is not a list: the member is the collection, so an answer that carries no list is
/// an answer a client cannot read the collection off at all.
fn collection_member(body: &Value, case: &str) -> Vec<Value> {
    let member = body.get(PAGE_MEMBER).unwrap_or_else(|| {
        panic!(
            "case {case}: expected the collection member {PAGE_MEMBER:?} present, got {body:?}"
        )
    });
    member
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case}: expected the collection member to be a list, got {member:?} in \
                 {body:?}"
            )
        })
        .clone()
}

/// GET `uri`, asserting the 200 every readable collection of this service answers, and answer the
/// whole body.
async fn listed(gateway: &Gateway, uri: &str, case: &str) -> Value {
    let answer = gateway.call("GET", uri, None).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body
}

/// The URI `domain_name`'s mappings are listed through, carrying `query` when it is not empty.
fn mapping_listing(domain_name: &str, query: &str) -> String {
    if query.is_empty() {
        format!("/domainnames/{domain_name}/basepathmappings")
    } else {
        format!("/domainnames/{domain_name}/basepathmappings?{query}")
    }
}

/// Read `domain_name`'s mappings at every page size and from every cursor `created` holds,
/// asserting the collection member is PRESENT as a list each time and that the whole collection
/// is reported by the sizes that hold it.
async fn member_at_every_read(gateway: &Gateway, domain_name: &str, created: &[String], case: &str) {
    for size in PAGE_SIZES {
        // No cursor starts at the first element; a cursor is the base path of an element the
        // sequence holds, which is where its page resumes.
        for cursor in std::iter::once(None).chain(created.iter().map(Some)) {
            let query = match cursor {
                None => size.to_string(),
                Some(base_path) if size.is_empty() => format!("position={base_path}"),
                Some(base_path) => format!("{size}&position={base_path}"),
            };
            let case = format!("{case} read with {query:?}");
            let body = listed(gateway, &mapping_listing(domain_name, &query), &case).await;
            let reported = collection_member(&body, &case);
            let paths: Vec<String> = reported
                .iter()
                .map(|item| string_member(item, "basePath", &case))
                .collect();
            // How many elements the page can hold: the size the request asked for, held inside
            // the published range, else the documented default.
            let window = match size {
                "" => 25,
                "limit=1" => 1,
                "limit=25" => 25,
                _ => 500,
            };
            let start = match cursor {
                None => 0,
                Some(base_path) => created
                    .iter()
                    .position(|held| held == base_path)
                    .unwrap_or_else(|| panic!("case {case}: the cursor names a created mapping")),
            };
            let expected: Vec<String> = created
                .iter()
                .skip(start)
                .take(window)
                .cloned()
                .collect();
            assert_eq!(
                paths, expected,
                "case {case}: expected the page {expected:?}, got {body:?}"
            );
        }
    }
}

/// RULE: the collection member of a base path mapping listing is there to be read at every count
/// the collection passes through as a caller fills it and empties it again — the empty list where
/// the collection holds nothing, which is what a client reading it unconditionally sees after it
/// has deleted the last mapping.
#[tokio::test]
async fn a_collection_read_always_carries_the_collection_member() {
    let gateway = Gateway::new();
    let (api, stage) = deployed_api(&gateway, "member-present-api", "prod").await;
    let domain_name = "member-present.example.com";
    created_domain(&gateway, domain_name, json!({})).await;

    // Count 0, before anything is mapped: the member is there, carrying nothing.
    let mut created: Vec<String> = Vec::new();
    member_at_every_read(&gateway, domain_name, &created, "a domain name with no mapping").await;

    // Up through every count the collection holds, one spelling of a base path at a time.
    for base_path in BASE_PATHS {
        // The documented `(none)` mapping is the one a request spells by naming no `basePath`
        // at all, so that row sends none.
        let body = if base_path == "(none)" {
            json!({ "restApiId": api, "stage": stage })
        } else {
            json!({ "basePath": base_path, "restApiId": api, "stage": stage })
        };
        let answer = create_mapping(&gateway, domain_name, body).await;
        assert_eq!(
            answer.status, 201,
            "case CreateBasePathMapping({base_path:?}): expected 201, got {} with {:?}",
            answer.status, answer.body
        );
        created.push(string_member(&answer.body, "basePath", base_path));
        let case = format!("a domain name carrying {} mapping(s)", created.len());
        member_at_every_read(&gateway, domain_name, &created, &case).await;
    }

    // ...and down to nothing again: the delete of the LAST mapping is exactly the call a
    // teardown makes before it deletes the domain name, and the listing after it still carries
    // the member.
    while let Some(removed) = created.pop() {
        deleted(
            &gateway,
            &format!("/domainnames/{domain_name}/basepathmappings/{removed}"),
            &removed,
        )
        .await;
        let case = format!("a domain name emptied down to {} mapping(s)", created.len());
        member_at_every_read(&gateway, domain_name, &created, &case).await;
    }

    // The empty collection reads as a list of length zero, which is what a client counting it
    // sees rather than a key that is not there.
    let body = listed(
        &gateway,
        &mapping_listing(domain_name, ""),
        "the emptied collection",
    )
    .await;
    assert_eq!(
        collection_member(&body, "the emptied collection"),
        Vec::<Value>::new(),
        "case the emptied collection: expected the empty list, got {body:?}"
    );
}

/// RULE: the member is the collection for EVERY collection this service publishes, not for one
/// listing — so each of them answers a list a client can count, whether it holds elements (the
/// records an API is created with) or nothing at all.
#[tokio::test]
async fn every_collection_of_this_service_carries_its_member() {
    let gateway = Gateway::new();
    let (api, _root) = create_api(&gateway, "every-collection-api").await;
    let domain_name = "every-collection.example.com";
    created_domain(&gateway, domain_name, json!({})).await;
    let plan = gateway
        .call("POST", "/usageplans", Some(json!({ "name": "every-plan" })))
        .await;
    assert_eq!(
        plan.status, 201,
        "case CreateUsagePlan: expected 201, got {} with {:?}",
        plan.status, plan.body
    );
    let plan_id = string_member(&plan.body, "id", "CreateUsagePlan");

    // Every collection read of this service, named by the operation that answers it: the
    // account's own, an API's children, a usage plan's metered keys, a domain name's mappings
    // and the catalogue of SDK types.
    let rows: Vec<(&str, String)> = vec![
        ("GetRestApis", "/restapis".to_string()),
        ("GetApiKeys", "/apikeys".to_string()),
        ("GetUsagePlans", "/usageplans".to_string()),
        ("GetClientCertificates", "/clientcertificates".to_string()),
        ("GetVpcLinks", "/vpclinks".to_string()),
        ("GetDomainNames", "/domainnames".to_string()),
        (
            "GetDomainNameAccessAssociations",
            "/domainnameaccessassociations".to_string(),
        ),
        ("GetSdkTypes", "/sdktypes".to_string()),
        ("GetDeployments", format!("/restapis/{api}/deployments")),
        ("GetAuthorizers", format!("/restapis/{api}/authorizers")),
        ("GetModels", format!("/restapis/{api}/models")),
        ("GetResources", format!("/restapis/{api}/resources")),
        (
            "GetRequestValidators",
            format!("/restapis/{api}/requestvalidators"),
        ),
        (
            "GetDocumentationParts",
            format!("/restapis/{api}/documentation/parts"),
        ),
        (
            "GetDocumentationVersions",
            format!("/restapis/{api}/documentation/versions"),
        ),
        ("GetStages", format!("/restapis/{api}/stages")),
        (
            "GetGatewayResponses",
            format!("/restapis/{api}/gatewayresponses"),
        ),
        ("GetUsagePlanKeys", format!("/usageplans/{plan_id}/keys")),
        (
            "GetBasePathMappings",
            format!("/domainnames/{domain_name}/basepathmappings"),
        ),
    ];

    for (case, uri) in &rows {
        let body = listed(&gateway, uri, case).await;
        // The member is there as a list; whether that list is empty is what the records say,
        // and either way a client reads it off the same member.
        let reported = collection_member(&body, case);
        // Read again: the member is reported the same way, so nothing about it depends on the
        // read itself.
        let again = listed(&gateway, uri, case).await;
        assert_eq!(
            collection_member(&again, case),
            reported,
            "case {case}: a read must not change the collection, got {again:?}"
        );
    }
}
