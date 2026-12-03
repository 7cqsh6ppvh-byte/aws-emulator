// SPDX-License-Identifier: CC0-1.0

//! What a deployed method's mapping templates render, end to end over the wire, for the whole
//! VELOCITY SURFACE a mapping template is written against.
//!
//! RULE: an integration's `requestTemplates` and an integration response's `responseTemplates`
//! are "a map of Velocity templates that are applied on the request payload"
//! (`Integration$requestTemplates`), so what a template may name is THAT LANGUAGE over the
//! values of the call: its operators, including the arithmetic that folds a count or a sum out
//! of them; the collections it spells (a list, a range, a map) and the text each writes itself
//! as; the statements that end a repetition (`#break`) or the rendering (`#stop`); the
//! transformations `$util` documents, including the JSON parse whose result is then navigated;
//! every view of the METHOD REQUEST's parameters, under either name for them
//! (`$input.params()` and `method.request.{location}.{name}`), with a repeated query-string
//! name resolving to its LAST value single-valued and to all of them under the multi-value
//! spelling; and the `$context` maps API Gateway fills for every call, whose absent member is a
//! value the call does not have rather than a template the stage cannot render. A loop makes at
//! most the 1,000 passes the service's quota table states for one `#foreach`.
//!
//! The rows vary what the rule generalises over: WHICH construct the template carries, WHERE
//! its operands come from (a literal, a `#set` binding, the payload the integration answered,
//! the request's own parameters, the call's context), and — for the parameter views — HOW MANY
//! times the request sent the name each one reads.
//!
//! The `MOCK` integration is what carries the rows: "for testing without actually invoking the
//! backend" (`IntegrationType`), its rendered request template IS what the integration
//! answered, so one method states both the document a template reads and the template that
//! reads it, with nothing outside this service in the way. The sibling suites
//! `mapping_template_map_views` and `mapping_template_value_accessors` read the same rule over
//! a map's collection views and over the accessors of one value.

use crate::mapping_template_map_views::{assert_rows, Row, STATUS_ONLY};

/// The document the rows that read a payload answer from their `MOCK`: the status that selects
/// the integration response, a list to iterate and fold, a nested member, a JSON document
/// carried as TEXT for `$util.parseJson` to read, and a value with the characters a JavaScript
/// string escape names.
const ANSWERED: &str = r#"{"statusCode":200,"items":[2,3,5],"nested":{"deep":"value"},
                           "doc":"{\"a\":{\"b\":[7,8]}}","raw":"say \"hi\" C:\\dir/sub"}"#;

const ROWS: &[Row] = &[
    Row {
        case: "the arithmetic that folds a list the integration answered into one number",
        path_part: "folded",
        answered: ANSWERED,
        template: "#set($n = 0)#foreach($i in $input.path('$.items'))#set($n = $n + $i)#end\
                   #set($doubled = $n * 2){\"sum\":$n,\"doubled\":$doubled}",
        query: "",
        status: 200,
        body: r#"{"sum":10,"doubled":20}"#,
    },
    Row {
        case: "a count of the passes a loop over a literal range made",
        path_part: "counted",
        answered: STATUS_ONLY,
        template: "#set($n = 0)#foreach($i in [1..7])#set($n = $n + 1)#end{\"passes\":$n}",
        query: "",
        status: 200,
        body: r#"{"passes":7}"#,
    },
    Row {
        case: "a loop at the service's own per-loop bound",
        path_part: "bounded",
        answered: STATUS_ONLY,
        template: "#set($n = 0)#foreach($i in [1..1000])#set($n = $n + 1)#end{\"passes\":$n}",
        query: "",
        status: 200,
        body: r#"{"passes":1000}"#,
    },
    Row {
        case: "a loop over a range past that bound, which the stage cannot render",
        path_part: "unbounded",
        answered: STATUS_ONLY,
        template: "#set($n = 0)#foreach($i in [1..1001])#set($n = $n + 1)#end{\"passes\":$n}",
        query: "",
        status: 500,
        body: crate::mapping_template_map_views::UNPERFORMED,
    },
    Row {
        case: "#break, which ends the loop where a value of the call says so",
        path_part: "broken",
        answered: STATUS_ONLY,
        template: "{\"upto\":\"#foreach($i in [1..9])$i#if($i == 3)#break#end#end\"}",
        query: "",
        status: 200,
        body: r#"{"upto":"123"}"#,
    },
    Row {
        case: "#stop, which ends the rendering where it stands",
        path_part: "stopped",
        answered: STATUS_ONLY,
        template: "{\"upto\":\"#foreach($i in [1..3])$i#end\"}#stop{\"never\":true}",
        query: "",
        status: 200,
        body: r#"{"upto":"123"}"#,
    },
    Row {
        case: "$util.parseJson of a document carried as text, navigated by member and position",
        path_part: "parsed",
        answered: ANSWERED,
        template: "#set($p = $util.parseJson($input.path('$.doc')))\
                   {\"second\":$p.a.b[1],\"first\":$p.a.b.get(0),\"size\":$p.a.b.size()}",
        query: "",
        status: 200,
        body: r#"{"second":8,"first":7,"size":2}"#,
    },
    Row {
        case: "$util.base64Decode of text that was encoded, and of text that was not",
        path_part: "decoded",
        answered: STATUS_ONLY,
        template: "{\"encoded\":\"$util.base64Decode('c2VjcmV0')\",\
                   \"matched\":#if($util.base64Decode('plain-token') == 'secret')true\
                   #{else}false#end}",
        query: "",
        status: 200,
        body: r#"{"encoded":"secret","matched":false}"#,
    },
    Row {
        case: "the JavaScript escape of the characters that grammar names",
        path_part: "escaped",
        answered: ANSWERED,
        template: "{\"escaped\":\"$util.escapeJavaScript($input.path('$.raw'))\"}",
        query: "",
        status: 200,
        body: r#"{"escaped":"say \"hi\" C:\\dir\/sub"}"#,
    },
    Row {
        case: "a repeated query-string name, every single-valued spelling and the multi-value one",
        path_part: "repeated",
        answered: STATUS_ONLY,
        template: "{\"last\":\"$input.params('tag')\",\
                   \"view\":\"$input.params().querystring.tag\",\
                   \"method\":\"$method.request.querystring.tag\",\
                   \"all\":\"$method.request.multivaluequerystring.tag\",\
                   \"count\":$input.params().multivaluequerystring.tag.size(),\
                   \"first\":\"$method.request.multivaluequerystring.tag[0]\"}",
        query: "?tag=first&tag=second&tag=third",
        status: 200,
        body: r#"{"last":"third","view":"third","method":"third","all":"[first, second, third]","count":3,"first":"first"}"#,
    },
    Row {
        case: "a query-string name the request sent once, under both spellings",
        path_part: "single",
        answered: STATUS_ONLY,
        template: "{\"one\":\"$method.request.querystring.tag\",\
                   \"all\":\"$method.request.multivaluequerystring.tag\"}",
        query: "?tag=only",
        status: 200,
        body: r#"{"one":"only","all":"[only]"}"#,
    },
    Row {
        case: "a member of the $context maps this call carries no value for",
        path_part: "identity",
        answered: STATUS_ONLY,
        template: "{\"caller\":\"$context.identity.caller\",\
                   \"tier\":\"$context.authorizer.tier\",\
                   \"method\":\"$context.httpMethod\"}",
        query: "",
        status: 200,
        body: r#"{"caller":"","tier":"","method":"GET"}"#,
    },
    Row {
        case: "a collection of the call, which renders as that collection's own text",
        path_part: "written",
        answered: ANSWERED,
        template: "{\"nested\":\"$input.path('$.nested')\",\"items\":\"$input.path('$.items')\"}",
        query: "",
        status: 200,
        body: r#"{"nested":"{deep=value}","items":"[2, 3, 5]"}"#,
    },
    Row {
        case: "$input.json of a place the answered document does not carry",
        path_part: "absent",
        answered: ANSWERED,
        template: "{\"there\":$input.json('$.nested'),\"absent\":$input.json('$.nope')}",
        query: "",
        status: 200,
        body: r#"{"there":{"deep":"value"},"absent":null}"#,
    },
    Row {
        case: "the accessors of a value that take a pattern or a replacement",
        path_part: "patterned",
        answered: r#"{"statusCode":200,"id":"a1-b2-c3"}"#,
        template: "#set($id = $input.path('$.id'))\
                   {\"shaped\":#if($id.matches('[a-z0-9-]+'))true#{else}false#end,\
                   \"parts\":$id.split('-').size(),\
                   \"digits\":\"$id.replaceAll('[a-z]','')\",\
                   \"joined\":\"$id.replace('-','_')\"}",
        query: "",
        status: 200,
        // `split` and `replaceAll` take the argument as a PATTERN, so a character class
        // matches what it matches; `replace` takes it as TEXT.
        body: r#"{"shaped":true,"parts":3,"digits":"1-2-3","joined":"a1_b2_c3"}"#,
    },
];

/// RULE: see the module docs — the whole Velocity surface a mapping template is written
/// against is rendered from the values of the call it serves.
#[tokio::test]
async fn a_mapping_template_renders_the_whole_language_over_the_values_of_the_call() {
    assert_rows("mapping-template-language-surface", ROWS).await;
}
