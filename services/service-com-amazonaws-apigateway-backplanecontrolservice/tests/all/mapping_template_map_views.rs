// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose mapping template calls one of a MAP's own accessors answers,
//! end to end over the wire.
//!
//! RULE: an integration's `requestTemplates` and an integration response's `responseTemplates`
//! are "a map of Velocity templates that are applied on the request payload"
//! (`Integration$requestTemplates`), and the values such a template reads are that language's
//! Java objects — an object is a `java.util.Map` — so a call written on a value it reached is a
//! method of THAT value's type. Every accessor of the type whose result is a function of the
//! value and its arguments alone is answered, the map's COLLECTION VIEWS and its key test
//! (`keySet()`, `values()`, `entrySet()`, `containsKey()`) exactly as much as the accessors that
//! answer a scalar (`size()`, `isEmpty()`): a view is what a template has to call to walk a map
//! whose KEYS it does not know in advance — `#foreach($k in $map.keySet())`, the form every
//! template that maps the request's own parameters (`$input.params().querystring`) is written
//! with — so a template carrying one is RENDERED rather than reported as an integration this
//! emulator cannot perform.
//!
//! The rows vary what the rule generalises over: WHICH view is called (`keySet`, `values`,
//! `entrySet`, `containsKey`, and a view with a further accessor chained on it), WHICH map it is
//! called on (the request's own query-string parameters, and a sub-document of what the
//! integration answered), HOW MANY entries that map has (none, one, several), and the value a
//! view is asked of that is NO map at all, which leaves the template unrendered. The sibling
//! suite `mapping_template_value_accessors` reads the same rule over the accessors of a
//! parameter's own TEXT and over the one kind of method the policy leaves out.
//!
//! The `MOCK` integration is what carries the rows: "for testing without actually invoking the
//! backend" (`IntegrationType`), its rendered request template IS what the integration
//! answered, so one method states both the document a template reads and the template that
//! reads it, with nothing outside this service in the way. The second test drives the whole
//! published shape instead — an `apiKeyRequired` method whose key a usage plan meters for the
//! invoked stage — because that is how such a stage is called by a client that is not this
//! suite.

use serde_json::{json, Value};

use crate::api_key_lifecycle::create_key;
use crate::execute_api_data_plane::{
    deploy, integration_response, invoke, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{create_api, create_resource, string_member, Gateway};
use crate::usage_plan_key_lifecycle::create_usage_plan_key;
use crate::usage_plan_lifecycle::create_usage_plan;

/// The stage every api below is deployed to.
///
/// `pub(crate)` with the helpers beside it, for the sibling suite that reads the same rule over
/// another family of accessors.
pub(crate) const STAGE: &str = "live";

/// The media type both template maps are keyed by, which is the type a request declaring none
/// is read as for template selection.
const JSON: &str = "application/json";

/// The one key type a `UsagePlanKey` takes: "Currently, the valid key type is `API_KEY`"
/// (`smithy_query(query="doc", shape="UsagePlanKey", member="type")`).
const API_KEY_TYPE: &str = "API_KEY";

/// The response template the recorded form of this rule is written with: the request's own
/// query-string map bound by a `#set`, its keys walked by a `#foreach`, and each name and
/// value written through `$util.escapeJavaScript`.
const QUERY_TEMPLATE: &str = "#set($q = $input.params().querystring)\n\
                              {\"query\": {#foreach($k in $q.keySet())\
                              \"$util.escapeJavaScript($k)\": \
                              \"$util.escapeJavaScript($q.get($k))\"\
                              #if($foreach.hasNext), #end#end}}";

/// One method of the api: the document its `MOCK` answers, the response template that reads
/// that document and the request's parameters, the query string the call carries, and what the
/// client is served.
///
/// `pub(crate)` for the sibling suite, which carries rows of its own in the same shape.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    /// The path part the method sits under, which is also what the invoke addresses.
    pub(crate) path_part: &'static str,
    /// The `requestTemplates` entry, which a `MOCK` answers verbatim: the `statusCode` it
    /// names selects the integration response, and the rest is the document the response
    /// template below may read.
    pub(crate) answered: &'static str,
    /// The `responseTemplates` entry of that integration response.
    pub(crate) template: &'static str,
    /// The query string the invoke carries, `""` for a call that carries none.
    pub(crate) query: &'static str,
    /// The status the caller is answered with.
    pub(crate) status: u16,
    /// The body the caller is served.
    pub(crate) body: &'static str,
}

/// The document a row that reads only the request's parameters answers: the status that
/// selects the integration response and nothing else.
pub(crate) const STATUS_ONLY: &str = r#"{"statusCode":200}"#;

/// The body an integration this emulator could not perform earns: the api's own
/// `API_CONFIGURATION_ERROR` gateway response.
pub(crate) const UNPERFORMED: &str = r#"{"message": "Internal server error"}"#;

const ROWS: &[Row] = &[
    Row {
        case: "the recorded form: one query-string parameter walked through keySet",
        path_part: "one",
        answered: STATUS_ONLY,
        template: QUERY_TEMPLATE,
        query: "?probe=p-1",
        status: 200,
        body: r#"{"query": {"probe": "p-1"}}"#,
    },
    Row {
        case: "several query-string parameters, separated by the loop's own hasNext",
        path_part: "several",
        answered: STATUS_ONLY,
        template: QUERY_TEMPLATE,
        query: "?alpha=1&beta=2&gamma=3",
        status: 200,
        body: r#"{"query": {"alpha": "1", "beta": "2", "gamma": "3"}}"#,
    },
    Row {
        case: "no query-string parameter at all, whose keySet is empty",
        path_part: "none",
        answered: STATUS_ONLY,
        template: QUERY_TEMPLATE,
        query: "",
        status: 200,
        body: r#"{"query": {}}"#,
    },
    Row {
        case: "the values view of the same map",
        path_part: "values",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"values\":[#foreach($v in $q.values())\"$v\"\
                   #if($foreach.hasNext),#end#end]}",
        query: "?a=one&b=two",
        status: 200,
        body: r#"{"values":["one","two"]}"#,
    },
    Row {
        case: "the entrySet view, each entry read as its key and its value",
        path_part: "entries",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"entries\":[#foreach($e in $q.entrySet())\
                   {\"k\":\"$e.key\",\"v\":\"$e.value\"}#if($foreach.hasNext),#end#end]}",
        query: "?a=1&b=2",
        status: 200,
        body: r#"{"entries":[{"k":"a","v":"1"},{"k":"b","v":"2"}]}"#,
    },
    Row {
        case: "containsKey of a name the request sent",
        path_part: "present",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"has\":#if($q.containsKey('probe'))true#{else}false#end}",
        query: "?probe=p-1",
        status: 200,
        body: r#"{"has":true}"#,
    },
    Row {
        case: "containsKey of a name the request did not send",
        path_part: "absent",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"has\":#if($q.containsKey('probe'))true#{else}false#end}",
        query: "?other=p-1",
        status: 200,
        body: r#"{"has":false}"#,
    },
    Row {
        case: "an accessor chained onto a view, which is an accessor of the collection it \
               answered",
        path_part: "counted",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring){\"count\":$q.keySet().size()}",
        query: "?a=1&b=2",
        status: 200,
        body: r#"{"count":2}"#,
    },
    Row {
        case: "a view of a map the INTEGRATION answered rather than one of the request",
        path_part: "answered",
        answered: r#"{"statusCode":200,"Counts":{"a":1,"b":2}}"#,
        template: "#set($root = $input.path('$'))\
                   {\"keys\":[#foreach($k in $root.Counts.keySet())\"$k\"\
                   #if($foreach.hasNext),#end#end]}",
        query: "",
        status: 200,
        body: r#"{"keys":["a","b"]}"#,
    },
    Row {
        case: "a map view asked of a value that is no map, which the type does not carry",
        path_part: "unmapped",
        answered: r#"{"statusCode":200,"Items":[1,2]}"#,
        template: "#set($root = $input.path('$'))\
                   {\"keys\":\"#foreach($k in $root.Items.keySet())$k#end\"}",
        // The integration could not be performed at all, which is the api's own
        // `API_CONFIGURATION_ERROR` response rather than a body nothing rendered.
        query: "",
        status: 500,
        body: UNPERFORMED,
    },
];

/// Stand one row's method up: a `MOCK` whose request template answers the row's document and
/// whose integration response maps it through the row's template.
///
/// `pub(crate)` for the sibling suite; see [`Row`].
pub(crate) async fn given_method(gateway: &Gateway, api: &str, root: &str, row: &Row) {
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
    mock_integration(gateway, api, &resource, row.answered, row.template).await;
}

/// The `MOCK` integration, the method response and the integration response one method of
/// these suites carries: the document the `MOCK` answers and the template that maps it.
///
/// `pub(crate)` for the sibling suite; see [`Row`].
pub(crate) async fn mock_integration(
    gateway: &Gateway,
    api: &str,
    resource: &str,
    answered: &str,
    template: &str,
) {
    put_integration(
        gateway,
        api,
        resource,
        "GET",
        json!({
            "type": "MOCK",
            "requestTemplates": { JSON: answered },
            "passthroughBehavior": "NEVER",
        }),
    )
    .await;
    method_response(gateway, api, resource, "GET", "200", json!({})).await;
    integration_response(
        gateway,
        api,
        resource,
        "GET",
        "200",
        json!({
            "statusCode": "200",
            "responseTemplates": { JSON: template },
        }),
    )
    .await;
}

/// Drive every row of `rows` against one api deployed to [`STAGE`], asserting the status and the
/// body each earns.
///
/// `pub(crate)` for the sibling suite, which drives its own rows the same way.
pub(crate) async fn assert_rows(name: &str, rows: &[Row]) {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, name).await;
    for row in rows {
        given_method(&gateway, &api, &root, row).await;
    }
    deploy(&gateway, &api, STAGE).await;

    for row in rows {
        let case = row.case;
        let path = format!("/{STAGE}/{}{}", row.path_part, row.query);
        let answered = invoke(&gateway, &api, "GET", &path, &[]).await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?} (GET {path}): expected HTTP {}, got {} with {:?}",
            row.status, answered.status, answered.body
        );
        assert_eq!(
            answered.body, row.body,
            "case {case:?} (GET {path}): expected the body {:?}, got {:?}",
            row.body, answered.body
        );
        // What such a template renders is a DOCUMENT, not text that merely looks like one:
        // every served body is read back as JSON, so a missing separator or a stray pass is
        // caught here as well as in the text above.
        assert!(
            serde_json::from_str::<Value>(&answered.body).is_ok(),
            "case {case:?} (GET {path}): expected the body to be a JSON document, got {:?}",
            answered.body
        );
    }
}

#[tokio::test]
async fn a_mapping_template_resolves_the_views_of_the_map_it_reached() {
    assert_rows("mapping-template-map-views", ROWS).await;
}

/// A distinct API key value of the 40 characters AWS mints: a key's value is unique per
/// account, so the one minted here is spelled out in full.
const KEY_VALUE: &str = "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk01";

/// RULE (the same one, over the whole PUBLISHED shape of such a stage): a method whose
/// `apiKeyRequired` is true, behind a `MOCK` whose integration response renders the request's
/// own query-string map, answers 200 with that rendered document for a request presenting the
/// value of an enabled key a usage plan meters for the invoked api stage — the 500 an
/// integration this emulator cannot perform earns is reserved for an integration that actually
/// could not be performed.
#[tokio::test]
async fn a_keyed_stage_renders_the_query_map_for_an_admitted_request() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "mapping-template-map-views-keyed").await;
    let created = create_resource(&gateway, &api, &root, "probe").await;
    let resource = string_member(&created, "id", "CreateResource(probe)");
    put_method(
        &gateway,
        &api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE", "apiKeyRequired": true }),
    )
    .await;
    mock_integration(&gateway, &api, &resource, STATUS_ONLY, QUERY_TEMPLATE).await;
    deploy(&gateway, &api, STAGE).await;

    let key = create_key(
        &gateway,
        "keyed",
        json!({ "name": "keyed", "value": KEY_VALUE, "enabled": true }),
    )
    .await;
    let key_id = string_member(&key, "id", "CreateApiKey(keyed)");
    let plan = create_usage_plan(
        &gateway,
        "keyed",
        json!({
            "name": "plan-keyed",
            "apiStages": [{ "apiId": api, "stage": STAGE }],
        }),
    )
    .await;
    let plan_id = string_member(&plan, "id", "CreateUsagePlan(keyed)");
    let added = create_usage_plan_key(&gateway, &plan_id, &key_id, API_KEY_TYPE).await;
    assert_eq!(
        added.status, 201,
        "case CreateUsagePlanKey: expected 201, got {} with {:?}",
        added.status, added.body
    );

    // Two rows over the one thing this rule generalises over here: what the admitted request
    // carries in its query string. The expectation is the rendered DOCUMENT rather than its
    // bytes, because the iteration order of a map view is the container's and not something
    // the service states.
    let rows: &[(&str, &str, Value)] = &[
        (
            "the single parameter the published shape sends",
            "?probe=p-1",
            json!({ "query": { "probe": "p-1" } }),
        ),
        (
            "two parameters, which the same template separates",
            "?probe=p-1&other=p-2",
            json!({ "query": { "probe": "p-1", "other": "p-2" } }),
        ),
    ];
    for (case, query, document) in rows {
        let path = format!("/{STAGE}/probe{query}");
        let answered = invoke(&gateway, &api, "GET", &path, &[("x-api-key", KEY_VALUE)]).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?} (GET {path}): expected HTTP 200, got {} with {:?}",
            answered.status, answered.body
        );
        let read = serde_json::from_str::<Value>(&answered.body).ok();
        assert_eq!(
            read.as_ref(),
            Some(document),
            "case {case:?} (GET {path}): expected the document {document}, got {:?}",
            answered.body
        );
    }
}
