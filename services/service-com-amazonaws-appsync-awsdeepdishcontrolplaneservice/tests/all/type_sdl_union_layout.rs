// SPDX-License-Identifier: CC0-1.0

//! The SDL layout a READ of a UNION type answers with, end to end over HTTP.
//!
//! One rule is asserted here, over a TABLE spanning the union definitions it generalises
//! over rather than over the one request that exposed the defect: a read of a type
//! (`GetType`, `ListTypes`) reports a union's `definition` as the service's own printing of
//! the stored declaration, whose member list is written over the lines a BODY is written
//! over — the declaring keyword and the type's name (with whatever directives the
//! definition carries) on a line of their own, then a blank line, then the ` = ` that opens
//! the list on a line of its own, then the member names on one line joined by ` | `, and
//! the document terminated by a newline — whatever text the definition arrived as and
//! whichever way it got into the API.
//!
//! The rows differ along what the rule generalises over: how many member types the union
//! names (one, two, three), whether the request wrote the declaration on one line or over
//! several, and whether the declaration carries a description, directives, or both. The
//! bytes are asserted exactly, since the bytes are what a client diffs or hashes, and the
//! layout is also asserted to be a round trip: the document a read answers declares the
//! same union again and renders identically.
//!
//! The layout of every OTHER kind of type — the `{ … }` bodies and the declarations that
//! have neither body nor list — is `type_sdl_rendering`'s table; this suite is the union's
//! own, and both go through the router the production emulator mounts.

use serde_json::Value;
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;

// The router, the API-creating helper and the type calls are the crate's shared test
// harness, reused rather than copied.
use super::graphql_api_lifecycle::router;
use super::graphql_types::{create_api, create_type, get_type};
use super::type_sdl_rendering::{create_schema, definition_of, list_types};

/// One row: a union as a request writes it, and the document a read of it answers with.
#[derive(Debug, Clone)]
struct Row {
    /// What the row covers, named in every assertion of it.
    label: &'static str,
    /// The name the declaration declares, which the type is addressed by.
    name: &'static str,
    /// The declaration as the request writes it.
    stated: &'static str,
    /// The document a read of the stored union answers with.
    rendered: &'static str,
}

/// Every shape a union declaration takes: one, two and three member types, written on one
/// line and over several, with and without a description and directives.
///
/// Source for the form a union declaration takes: GraphQL's SDL union type definition
/// (`union Name @directives = A | B`), which `CreateTypeRequest$definition` references the
/// SDL documentation for, and the `UNION` `__TypeKind` this service reports one under
/// (`state::UNION_KIND`).
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "a union over two member types",
            name: "SearchResult",
            stated: "union SearchResult = Post | Blog\n",
            rendered: "union SearchResult\n\n = \nPost | Blog\n",
        },
        Row {
            label: "a union over one member type",
            name: "Only",
            stated: "union Only = Post\n",
            rendered: "union Only\n\n = \nPost\n",
        },
        Row {
            label: "a union over three member types, written over several lines",
            name: "Anything",
            stated: "union Anything =\n  Post\n  | Blog\n  | Comment\n",
            rendered: "union Anything\n\n = \nPost | Blog | Comment\n",
        },
        Row {
            label: "a described union",
            name: "Described",
            stated: "\"\"\"Whatever a search finds.\"\"\"\nunion Described = Post | Blog\n",
            rendered: "\"\"\"Whatever a search finds.\"\"\"\nunion Described\n\n = \nPost | Blog\n",
        },
        Row {
            label: "a union carrying two directives",
            name: "Guarded",
            stated: "union Guarded @aws_api_key @aws_iam = Post | Blog\n",
            rendered: "union Guarded @aws_api_key @aws_iam\n\n = \nPost | Blog\n",
        },
        Row {
            label: "a described union carrying a directive, written on one line",
            name: "Both",
            stated: "\"\"\"Both at once.\"\"\" union Both @aws_api_key = Post | Comment",
            rendered: "\"\"\"Both at once.\"\"\"\nunion Both @aws_api_key\n\n = \nPost | Comment\n",
        },
    ]
}

/// The types the rows' unions refer to, and the root operation type a schema document
/// declares them beside, so a union declared inside a schema resolves against real object
/// types.
const MEMBER_TYPES: &str = "type Query {\n  find: Post\n}\n\
                            type Post {\n  id: ID!\n}\n\
                            type Blog {\n  id: ID!\n}\n\
                            type Comment {\n  id: ID!\n}\n";

/// The union named `name` in a listing answer, or `None` when the listing does not report
/// it.
fn listed(body: &Value, name: &str) -> Option<Value> {
    body["types"]
        .as_array()
        .and_then(|types| {
            types
                .iter()
                .find(|listed| listed["name"].as_str() == Some(name))
        })
        .cloned()
}

#[tokio::test]
async fn a_read_answers_the_union_member_list_over_its_own_lines() {
    let router = router();
    let api_id = create_api(&router, "union-sdl-layout").await;

    for row in rows() {
        let created = create_type(&router, &api_id, row.stated, state::SDL_FORMAT).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: expected CreateType 200, got {created:?}",
            row.label
        );
        // The call that STATED the definition answers it back as the request wrote it.
        assert_eq!(
            definition_of(&created.body["type"]),
            row.stated,
            "case {:?}: expected the create to answer the stated definition {:?}, got {:?}",
            row.label,
            row.stated,
            definition_of(&created.body["type"])
        );

        let read = get_type(&router, &api_id, row.name, state::SDL_FORMAT).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected GetType 200, got {read:?}",
            row.label
        );
        assert_eq!(
            definition_of(&read.body["type"]),
            row.rendered,
            "case {:?}: expected GetType to answer {:?}, got {:?}",
            row.label,
            row.rendered,
            definition_of(&read.body["type"])
        );
    }

    // A listing reports the same document the single read does, for every union held.
    let listing = list_types(&router, &api_id, state::SDL_FORMAT).await;
    assert_eq!(
        listing.status, 200,
        "case the listing: expected ListTypes 200, got {listing:?}"
    );
    for row in rows() {
        let reported = listed(&listing.body, row.name).unwrap_or_else(|| {
            panic!(
                "case {:?}: expected {:?} in the listing, got {listing:?}",
                row.label, row.name
            )
        });
        assert_eq!(
            definition_of(&reported),
            row.rendered,
            "case {:?}: expected ListTypes to answer {:?}, got {:?}",
            row.label,
            row.rendered,
            definition_of(&reported)
        );
    }
}

#[tokio::test]
async fn a_union_declared_by_a_schema_document_is_rendered_the_same_way() {
    let router = router();
    let api_id = create_api(&router, "union-sdl-layout-schema").await;

    // One document declaring every row's union, in a layout of the document's own: a union
    // that arrived inside a schema is reported with the same document as one created on its
    // own.
    let mut document = String::from(MEMBER_TYPES);
    for row in rows() {
        document.push('\n');
        document.push_str(row.stated);
    }
    create_schema(&router, &api_id, &document).await;

    for row in rows() {
        let read = get_type(&router, &api_id, row.name, state::SDL_FORMAT).await;
        assert_eq!(
            definition_of(&read.body["type"]),
            row.rendered,
            "case {:?} declared by a schema document: expected GetType to answer {:?}, got {:?}",
            row.label,
            row.rendered,
            definition_of(&read.body["type"])
        );
    }
}

#[tokio::test]
async fn the_rendered_union_declares_the_same_union_again() {
    let router = router();
    let first = create_api(&router, "union-sdl-layout-first").await;
    let second = create_api(&router, "union-sdl-layout-round-trip").await;

    for row in rows() {
        let created = create_type(&router, &first, row.stated, state::SDL_FORMAT).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: expected CreateType 200, got {created:?}",
            row.label
        );
        let rendered = definition_of(
            &get_type(&router, &first, row.name, state::SDL_FORMAT)
                .await
                .body["type"],
        )
        .to_string();

        // The document a read answers is itself a definition of the same union: creating
        // from it under another API declares the same name and renders the same document,
        // so a client can round-trip what it read.
        let again = create_type(&router, &second, &rendered, state::SDL_FORMAT).await;
        assert_eq!(
            again.status, 200,
            "case {:?}: expected the rendered document to be a definition, got {again:?}",
            row.label
        );
        assert_eq!(
            again.body["type"]["name"].as_str(),
            Some(row.name),
            "case {:?}: expected it to declare {:?}, got {again:?}",
            row.label,
            row.name
        );
        let read = get_type(&router, &second, row.name, state::SDL_FORMAT).await;
        assert_eq!(
            definition_of(&read.body["type"]),
            rendered,
            "case {:?}: expected the rendering to be stable, got {:?}",
            row.label,
            definition_of(&read.body["type"])
        );
    }
}
