// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ORDER `GetResources` reports an API's resource tree in.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The emulator, the request builder, the
//! `CreateRestApi`/`CreateResource` helpers and the definition builder are this crate's
//! existing harness, reused from `rest_api_lifecycle` and `rest_api_import`.
//!
//! The RULE under test: the collection reports an API's resources DEEPEST FIRST — every
//! resource before the resource it hangs off, so the implicit root resource, which every
//! path of the API descends from, is reported last — with resources at one depth in
//! creation order. The order is a property of the TREE, so one tree is reported the same
//! way however it was built, and a `position`/`limit` walk of it reports exactly the same
//! sequence as one unpaged read.
//!
//! The rows span what the rule generalises over rather than repeating one call: the
//! number of resources (a tree of just the root through a tree of five), their nesting
//! depth (siblings at one depth, a chain three deep, a tree whose branches differ in
//! depth), the order they were created in, and how they came to be (a resource at a time
//! through `CreateResource`, and a whole definition through an import).

use serde_json::Value;

use crate::rest_api_import::put_definition;
use crate::rest_api_lifecycle::{
    create_api, page_items, resource_paths, resource_under, string_member, Gateway,
};

/// One row of the built-tree table: the case, the `(parent path, path part)` pairs to
/// create in order, and the paths the listing must report in order.
type TreeRow<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);

/// One row of the imported-tree table: the case, the paths the definition declares, and
/// the paths the listing must report in order.
type ImportRow<'a> = (&'a str, &'a [&'a str], &'a [&'a str]);

/// The OpenAPI definition declaring `paths`, each with a single `get` operation.
fn definition(title: &str, paths: &[&str]) -> String {
    let declared: Vec<String> = paths
        .iter()
        .map(|path| {
            format!(
                "    \"{path}\": {{\"get\": {{\"responses\": {{\"200\": \
                 {{\"description\": \"ok\"}}}}}}}}"
            )
        })
        .collect();
    format!(
        "{{\n  \"openapi\": \"3.0.1\",\n  \"info\": {{\"title\": \"{title}\", \
         \"version\": \"2026-01-01\"}},\n  \"paths\": {{\n{}\n  }}\n}}\n",
        declared.join(",\n")
    )
}

/// Build the resources of `pairs` — each `(parent path, path part)` — under `api`, whose
/// root resource is `root`, in the order they are listed.
async fn build_tree(gateway: &Gateway, api: &str, root: &str, pairs: &[(&str, &str)]) {
    let mut by_path: Vec<(String, String)> = vec![("/".to_string(), root.to_string())];
    for (parent_path, path_part) in pairs {
        let parent = by_path
            .iter()
            .find(|(path, _)| path == parent_path)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| panic!("the row's parent {parent_path:?} is created first"));
        let created = resource_under(gateway, api, &parent, path_part).await;
        let path = if *parent_path == "/" {
            format!("/{path_part}")
        } else {
            format!("{parent_path}/{path_part}")
        };
        by_path.push((path, created));
    }
}

/// Every resource of `api` as the listing reports it, one page of `limit` at a time, with
/// the `position` cursor each page hands back.
async fn walked_paths(gateway: &Gateway, api: &str, limit: usize, case: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    // One more page than there can be resources, so a cursor that never advances ends the
    // walk with a failure rather than looping.
    for _ in 0..64 {
        let uri = match &cursor {
            None => format!("/restapis/{api}/resources?limit={limit}"),
            Some(position) => {
                format!("/restapis/{api}/resources?limit={limit}&position={position}")
            }
        };
        let answer = gateway.call("GET", &uri, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200 from a page of {limit}, got {} with {:?}",
            answer.status, answer.body
        );
        for item in page_items(&answer.body, case) {
            paths.push(string_member(&item, "path", case));
        }
        match answer.body["position"].as_str() {
            Some(position) => cursor = Some(position.to_string()),
            None => return paths,
        }
    }
    panic!("case {case}: the paged walk of {limit} never reached the last page");
}

/// Assert `listed` reports every resource before the resource it hangs off: the rule the
/// ordering states, read off the paths themselves rather than off a row's expectation.
fn assert_children_precede_their_parents(listed: &[String], case: &str) {
    for (position, path) in listed.iter().enumerate() {
        if path == "/" {
            continue;
        }
        let Some((parent, _)) = path.rsplit_once('/') else {
            continue;
        };
        let parent = if parent.is_empty() { "/" } else { parent };
        if let Some(parent_position) = listed.iter().position(|candidate| candidate == parent) {
            assert!(
                parent_position > position,
                "case {case}: expected {path:?} before its parent {parent:?}, got {listed:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_resource_collection_reports_the_tree_deepest_first_and_the_root_last() {
    let rows: Vec<TreeRow> = vec![
        ("a tree of just the root resource", &[], &["/"]),
        (
            "two children of the root, in creation order at their depth",
            &[("/", "pets"), ("/", "owners")],
            &["/pets", "/owners", "/"],
        ),
        (
            "a chain three deep",
            &[("/", "a"), ("/a", "b"), ("/a/b", "c")],
            &["/a/b/c", "/a/b", "/a", "/"],
        ),
        (
            // Branches of different depths: the deeper branch is reported first whatever
            // order the branches were created in.
            "a branch two deep beside a later child of the root",
            &[("/", "pets"), ("/pets", "{petId}"), ("/", "owners")],
            &["/pets/{petId}", "/pets", "/owners", "/"],
        ),
        (
            // The SAME tree built in the other order: the deepest resource still leads
            // and the shallow siblings keep their own creation order.
            "the shallow child created before the deep branch",
            &[("/", "owners"), ("/", "pets"), ("/pets", "{petId}")],
            &["/pets/{petId}", "/owners", "/pets", "/"],
        ),
        (
            "five resources across three depths",
            &[
                ("/", "a"),
                ("/a", "b"),
                ("/a/b", "c"),
                ("/", "d"),
                ("/d", "e"),
            ],
            &["/a/b/c", "/a/b", "/d/e", "/a", "/d", "/"],
        ),
    ];

    let gateway = Gateway::new();
    for (case, pairs, expected) in &rows {
        let (api, root) = create_api(&gateway, &format!("order-{}", case.replace(' ', "-"))).await;
        build_tree(&gateway, &api, &root, pairs).await;

        let listed = resource_paths(&gateway, &api).await;
        let expected: Vec<String> = expected.iter().map(|path| (*path).to_string()).collect();
        assert_eq!(
            listed, expected,
            "case {case}: expected the tree reported {expected:?}, got {listed:?}"
        );
        assert_children_precede_their_parents(&listed, case);
        assert_eq!(
            listed.last().map(String::as_str),
            Some("/"),
            "case {case}: expected the root resource last, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn an_imported_tree_is_reported_in_the_same_order_a_built_one_is() {
    let rows: Vec<ImportRow> = vec![
        (
            "a greedy proxy path",
            &["/{proxy+}"],
            &["/{proxy+}", "/"],
        ),
        (
            "a path parameter under an implied ancestor",
            &["/pets/{petId}"],
            &["/pets/{petId}", "/pets", "/"],
        ),
        (
            "two declared paths of different depths",
            &["/pets", "/owners/{ownerId}"],
            &["/owners/{ownerId}", "/pets", "/owners", "/"],
        ),
    ];

    let gateway = Gateway::new();
    for (case, paths, expected) in &rows {
        let (api, _root) =
            create_api(&gateway, &format!("import-order-{}", case.replace(' ', "-"))).await;
        let imported = put_definition(
            &gateway,
            &api,
            Some("overwrite"),
            false,
            &definition(case, paths),
        )
        .await;
        assert_eq!(
            imported.status, 200,
            "case {case}: expected 200 from PutRestApi, got {} with {:?}",
            imported.status, imported.body
        );

        let listed = resource_paths(&gateway, &api).await;
        let expected: Vec<String> = expected.iter().map(|path| (*path).to_string()).collect();
        assert_eq!(
            listed, expected,
            "case {case}: expected the imported tree reported {expected:?}, got {listed:?}"
        );
        assert_children_precede_their_parents(&listed, case);
    }
}

#[tokio::test]
async fn a_paged_walk_of_the_collection_reports_the_same_sequence_as_one_read() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "order-paged").await;
    build_tree(
        &gateway,
        &api,
        &root,
        &[
            ("/", "pets"),
            ("/pets", "{petId}"),
            ("/pets/{petId}", "toys"),
            ("/", "owners"),
        ],
    )
    .await;

    let whole = resource_paths(&gateway, &api).await;
    assert_eq!(
        whole,
        vec![
            "/pets/{petId}/toys".to_string(),
            "/pets/{petId}".to_string(),
            "/pets".to_string(),
            "/owners".to_string(),
            "/".to_string(),
        ],
        "case unpaged: expected the tree deepest first, got {whole:?}"
    );

    // Rows differ in the page size: one resource at a time, a page that does not divide
    // the collection, one page exactly, and a page larger than the collection.
    for limit in [1_usize, 2, 3, 5, 9] {
        let case = format!("limit={limit}");
        let walked = walked_paths(&gateway, &api, limit, &case).await;
        assert_eq!(
            walked, whole,
            "case {case}: expected the paged walk to report {whole:?}, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn a_resource_the_collection_reports_carries_the_members_its_place_in_the_tree_gives_it() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "order-members").await;
    build_tree(&gateway, &api, &root, &[("/", "pets"), ("/pets", "{petId}")]).await;

    let answer = gateway
        .call("GET", &format!("/restapis/{api}/resources"), None)
        .await;
    assert_eq!(
        answer.status, 200,
        "case GetResources: expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    let items = page_items(&answer.body, "GetResources");
    assert_eq!(
        items.len(),
        3,
        "case GetResources: expected the root and its two descendants, got {items:?}"
    );

    // The leading item is the deepest resource, which carries its parent link and its own
    // last path segment; the trailing item is the root, which carries neither.
    let deepest = &items[0];
    assert_eq!(
        string_member(deepest, "path", "GetResources"),
        "/pets/{petId}".to_string(),
        "case GetResources: expected the deepest resource first, got {items:?}"
    );
    assert_eq!(
        deepest["pathPart"].as_str(),
        Some("{petId}"),
        "case GetResources: expected the deepest resource's own path part, got {deepest:?}"
    );
    assert!(
        deepest["parentId"].as_str().is_some(),
        "case GetResources: expected the deepest resource to name its parent, got {deepest:?}"
    );

    let last: &Value = &items[2];
    assert_eq!(
        string_member(last, "id", "GetResources"),
        root,
        "case GetResources: expected the root resource last, got {items:?}"
    );
    assert!(
        last.as_object().is_some_and(|members| {
            !members.contains_key("parentId") && !members.contains_key("pathPart")
        }),
        "case GetResources: the root resource has no parentId or pathPart, got {last:?}"
    );
}
