// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose mapping template ITERATES a collection answers, end to end
//! over the wire.
//!
//! RULE: an integration's `requestTemplates` and an integration response's
//! `responseTemplates` are "a map of Velocity templates that are applied on the request
//! payload" (`Integration$requestTemplates`), so the `#foreach($x in collection) … #end` of
//! that language renders the piece of template it closes ONCE PER ELEMENT of the collection
//! it names — the loop's own variable bound to the element, and the position of the pass bound
//! to `$foreach` (`index` from zero, `count` from one, `hasNext`) and to `$velocityCount`.
//! That is the only construct a template has for mapping a LIST the call carries into the
//! document it builds, which is what every integration whose backend answers a list of items
//! is mapped with; a template carrying one is RENDERED rather than reported as an integration
//! this emulator cannot perform.
//!
//! The rows vary what the rule generalises over: the SHAPE of the collection (a list of
//! objects, a one-element list, an empty list, a map, a literal range, a value that is no
//! collection at all), WHERE the pass's position is read (`$foreach.hasNext`,
//! `$foreach.index`, `$foreach.count`, `$velocityCount`), and the nesting (a loop inside a
//! loop, a choice inside a loop, a loop inside a choice nothing takes) — plus the directive
//! that is still none of the three this plane performs, which leaves the template unrendered.
//!
//! The `MOCK` integration is what carries the rows: "for testing without actually invoking the
//! backend" (`IntegrationType`), its rendered request template IS what the integration
//! answered, so one method states both the document a loop walks and the template that walks
//! it, with nothing outside this service in the way.

use serde_json::{json, Value};

use crate::execute_api_data_plane::{
    deploy, integration_response, invoke, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{create_api, create_resource, string_member, Gateway};

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The media type both template maps are keyed by, which is the type a request declaring none
/// is read as for template selection.
const JSON: &str = "application/json";

/// One method of the api: the document its `MOCK` answers, the response template that maps
/// that document, and what the client is served.
struct Row {
    case: &'static str,
    /// The path part the method sits under, which is also what the invoke addresses.
    path_part: &'static str,
    /// The `requestTemplates` entry, which a `MOCK` answers verbatim: the `statusCode` it
    /// names selects the integration response, and the rest is the document the response
    /// template below reads.
    answered: &'static str,
    /// The `responseTemplates` entry of that integration response.
    template: &'static str,
    /// The status the caller is answered with.
    status: u16,
    /// The body the caller is served.
    body: &'static str,
}

/// The document every row's `MOCK` answers below, written once: the status that selects the
/// integration response, beside the members each row's template walks.
const ITEMS: &str =
    r#"{"statusCode":200,"Items":[{"id":{"S":"a"},"n":{"N":"1"}},{"id":{"S":"b"},"n":{"N":"2"}}]}"#;

const ROWS: &[Row] = &[
    Row {
        case: "a list of objects, separated the way every mapping-template example separates \
               one",
        path_part: "items",
        answered: ITEMS,
        template: "#set($root = $input.path('$'))\
                   {\"items\":[#foreach($item in $root.Items)\
                   {\"id\":\"$item.id.S\",\"n\":$item.n.N}#if($foreach.hasNext),#end\
                   #end]}",
        status: 200,
        body: r#"{"items":[{"id":"a","n":1},{"id":"b","n":2}]}"#,
    },
    Row {
        case: "a list of one element, which the separator does not follow",
        path_part: "one",
        answered: r#"{"statusCode":200,"Items":[{"id":{"S":"only"}}]}"#,
        template: "#set($root = $input.path('$'))\
                   {\"items\":[#foreach($item in $root.Items)\"$item.id.S\"\
                   #if($foreach.hasNext),#end#end]}",
        status: 200,
        body: r#"{"items":["only"]}"#,
    },
    Row {
        case: "an empty list, whose body renders no pass at all",
        path_part: "none",
        answered: r#"{"statusCode":200,"Items":[]}"#,
        template: "#set($root = $input.path('$'))\
                   {\"items\":[#foreach($item in $root.Items)\"$item.id.S\"\
                   #if($foreach.hasNext),#end#end]}",
        status: 200,
        body: r#"{"items":[]}"#,
    },
    Row {
        case: "a member the answered document does not carry, which is no collection",
        path_part: "absent",
        answered: r#"{"statusCode":200,"Items":[]}"#,
        template: "#set($root = $input.path('$'))\
                   {\"items\":[#foreach($item in $root.Missing)\"$item\"#end]}",
        status: 200,
        body: r#"{"items":[]}"#,
    },
    Row {
        case: "a value that is no collection, which Velocity cannot iterate",
        path_part: "scalar",
        answered: r#"{"statusCode":200,"Name":"single"}"#,
        template: "#set($root = $input.path('$'))\
                   {\"items\":[#foreach($item in $root.Name)\"$item\"#end]}",
        status: 200,
        body: r#"{"items":[]}"#,
    },
    Row {
        case: "a map, whose VALUES are what a loop over it iterates",
        path_part: "map",
        answered: r#"{"statusCode":200,"Counts":{"a":{"N":"1"},"b":{"N":"2"}}}"#,
        template: "#set($root = $input.path('$'))\
                   {\"counts\":[#foreach($count in $root.Counts)$count.N\
                   #if($foreach.hasNext),#end#end]}",
        status: 200,
        body: r#"{"counts":[1,2]}"#,
    },
    Row {
        case: "the two spellings of the pass's position beside the loop variable",
        path_part: "positions",
        answered: ITEMS,
        template: "#set($root = $input.path('$'))\
                   {\"at\":\"#foreach($item in $root.Items)\
                   $velocityCount:$foreach.index:$foreach.count:$foreach.hasNext,#end\"}",
        status: 200,
        body: r#"{"at":"1:0:1:true,2:1:2:false,"}"#,
    },
    Row {
        case: "a literal range, the one collection the language spells rather than reads off \
               the call",
        path_part: "range",
        answered: r#"{"statusCode":200}"#,
        template: "{\"range\":\"#foreach($i in [2..4])$i#end\"}",
        status: 200,
        body: r#"{"range":"234"}"#,
    },
    Row {
        case: "a choice inside the loop, decided per element",
        path_part: "branching",
        answered: ITEMS,
        template: "#set($root = $input.path('$'))\
                   {\"kinds\":\"#foreach($item in $root.Items)\
                   #if($item.n.N == '1')first#{else}later#end;#end\"}",
        status: 200,
        body: r#"{"kinds":"first;later;"}"#,
    },
    Row {
        case: "a loop inside a loop, which leaves the outer pass's position standing",
        path_part: "nested",
        answered: r#"{"statusCode":200,"Groups":[{"items":[{"v":"a"},{"v":"b"}]},{"items":[{"v":"c"}]}]}"#,
        template: "#set($root = $input.path('$'))\
                   {\"groups\":\"#foreach($group in $root.Groups)\
                   #foreach($item in $group.items)$item.v#end:$velocityCount;#end\"}",
        status: 200,
        body: r#"{"groups":"ab:1;c:2;"}"#,
    },
    Row {
        case: "a loop inside a choice nothing takes, which renders nothing of its body",
        path_part: "unreached",
        answered: ITEMS,
        template: "#set($root = $input.path('$'))\
                   {\"items\":\"#if($root.Missing)\
                   #foreach($item in $root.Items)$item.id.S#end#{else}skipped#end\"}",
        status: 200,
        body: r#"{"items":"skipped"}"#,
    },
    Row {
        case: "the loop variable, which is the loop's own: what the template bound before it \
               stands again after it",
        path_part: "restored",
        answered: ITEMS,
        template: "#set($root = $input.path('$'))#set($item = 'held')\
                   {\"items\":\"#foreach($item in $root.Items)$item.id.S#end:$item\"}",
        status: 200,
        body: r#"{"items":"ab:held"}"#,
    },
    Row {
        case: "#break, which ends the loop at the element the call's own condition names",
        path_part: "broken",
        answered: ITEMS,
        template: "#set($root = $input.path('$'))\
                   {\"first\":\"#foreach($item in $root.Items)$item.id.S#break#end\"}",
        status: 200,
        body: r#"{"first":"a"}"#,
    },
    Row {
        case: "a directive that is none of the ones this plane performs, which leaves the \
               template unrendered",
        path_part: "unperformed",
        answered: ITEMS,
        template: "#macro(each)x#end\
                   #set($root = $input.path('$'))#foreach($item in $root.Items)#each()#end",
        // The integration could not be performed at all, which is the api's own
        // `API_CONFIGURATION_ERROR` response rather than a body nothing rendered.
        status: 500,
        body: r#"{"message": "Internal server error"}"#,
    },
];

/// Stand one row's method up: a `MOCK` whose request template answers the row's document and
/// whose integration response maps it through the row's template.
async fn given_method(gateway: &Gateway, api: &str, root: &str, row: &Row) {
    let created = create_resource(gateway, api, root, row.path_part).await;
    let resource = string_member(&created, "id", row.case);
    put_method(
        gateway,
        api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    put_integration(
        gateway,
        api,
        &resource,
        "GET",
        json!({
            "type": "MOCK",
            "requestTemplates": { JSON: row.answered },
            "passthroughBehavior": "NEVER",
        }),
    )
    .await;
    method_response(gateway, api, &resource, "GET", "200", json!({})).await;
    integration_response(
        gateway,
        api,
        &resource,
        "GET",
        "200",
        json!({
            "statusCode": "200",
            "responseTemplates": { JSON: row.template },
        }),
    )
    .await;
}

#[tokio::test]
async fn a_mapping_template_renders_its_loop_body_once_per_element() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "mapping-template-iteration").await;
    for row in ROWS {
        given_method(&gateway, &api, &root, row).await;
    }
    deploy(&gateway, &api, STAGE).await;

    for row in ROWS {
        let case = row.case;
        let answered = invoke(
            &gateway,
            &api,
            "GET",
            &format!("/{STAGE}/{}", row.path_part),
            &[],
        )
        .await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?}: expected HTTP {}, got {} with {:?}",
            row.status, answered.status, answered.body
        );
        assert_eq!(
            answered.body, row.body,
            "case {case:?}: expected the body {:?}, got {:?}",
            row.body, answered.body
        );
        // What a loop renders is a DOCUMENT, not text that merely looks like one: every row's
        // body is read back as JSON, so a missing separator or a stray pass is caught here as
        // well as in the text above.
        if row.status == 200 {
            assert!(
                serde_json::from_str::<Value>(&answered.body).is_ok(),
                "case {case:?}: expected the rendered body to be a JSON document, got {:?}",
                answered.body
            );
        }
    }
}
