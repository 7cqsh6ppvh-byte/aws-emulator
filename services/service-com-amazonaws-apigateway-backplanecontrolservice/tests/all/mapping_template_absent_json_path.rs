// SPDX-License-Identifier: CC0-1.0

//! What `$input.json('<path>')` renders for a path that selects NOTHING, end to end over the
//! wire, beside the paths that select something.
//!
//! RULE: `$input.json(x)` "evaluates a JSONPath expression and returns the results as a JSON
//! string", so what it renders is the JSON TEXT of the node the path selected — an object and a
//! list as that document, a number re-serialised from the digits the payload spelled, a string
//! quoted — and for a path that selects NOTHING it is the JSON text of the EMPTY value, the two
//! characters `""`, never the token `null`. That is what keeps a document a template builds
//! around an optional path a document at all: every path renders a well-formed JSON value, and
//! a member filled from a path the payload has nothing at carries TEXT a consumer can do string
//! work on rather than a null of another type.
//!
//! The rows differ along what the rule generalises over: WHAT the path selects (an object, a
//! list, a number whose spelling is not its shortest, a string, a nested member) and HOW it
//! selects nothing (a member the document does not carry at the top level, one inside a member
//! it does carry, and an index past the end of a list it carries).
//!
//! The `MOCK` integration is what carries the rows, through the crate's one harness for this
//! rule ([`crate::mapping_template_map_views::assert_rows`]): its rendered request template IS
//! the document the response template reads, so one method states both the payload and the
//! template that reads it. The renderer is the same for a template on either side of the
//! integration, so the request direction's own reading of the expression is pinned by the
//! module's unit rows rather than a second deployment here.

use crate::mapping_template_map_views::{assert_rows, Row};

/// The document every row's `MOCK` answers, and so the one its response template queries: the
/// status that selects the integration response, a list, a nested object, a number written with
/// a trailing zero, and a string.
const CATALOG: &str = r#"{"statusCode":200,"items":[2,3,5],"nested":{"deep":"value"},
                          "price":10.50,"sku":"a-1"}"#;

const ROWS: &[Row] = &[
    Row {
        case: "a path that selects an object, written as that document",
        path_part: "object",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.nested')}"#,
        query: "",
        status: 200,
        body: r#"{"value": {"deep":"value"}}"#,
    },
    Row {
        case: "a path that selects a list, written as that document",
        path_part: "list",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.items')}"#,
        query: "",
        status: 200,
        body: r#"{"value": [2,3,5]}"#,
    },
    Row {
        case: "a path that selects a number, re-serialised from the digits the payload spelled",
        path_part: "number",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.price')}"#,
        query: "",
        status: 200,
        body: r#"{"value": 10.5}"#,
    },
    Row {
        case: "a path that selects a string, which is quoted as JSON",
        path_part: "string",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.sku')}"#,
        query: "",
        status: 200,
        body: r#"{"value": "a-1"}"#,
    },
    Row {
        case: "a path that selects a member of a member",
        path_part: "nested",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.nested.deep')}"#,
        query: "",
        status: 200,
        body: r#"{"value": "value"}"#,
    },
    Row {
        case: "a path that selects nothing at the top level",
        path_part: "absent",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.missing')}"#,
        query: "",
        status: 200,
        body: r#"{"value": ""}"#,
    },
    Row {
        case: "a path that selects nothing inside a member the document does carry",
        path_part: "absent-nested",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.nested.missing')}"#,
        query: "",
        status: 200,
        body: r#"{"value": ""}"#,
    },
    Row {
        case: "an index past the end of the list the document carries",
        path_part: "absent-index",
        answered: CATALOG,
        template: r#"{"value": $input.json('$.items[9]')}"#,
        query: "",
        status: 200,
        body: r#"{"value": ""}"#,
    },
    Row {
        case: "a selected member beside one the document has nothing at, in one document",
        path_part: "both",
        answered: CATALOG,
        template: r#"{"there": $input.json('$.sku'), "absent": $input.json('$.missing')}"#,
        query: "",
        status: 200,
        body: r#"{"there": "a-1", "absent": ""}"#,
    },
];

/// RULE: see the module docs — the JSON text of the node a path selected, and the JSON text of
/// the empty value for a path that selected nothing.
#[tokio::test]
async fn input_json_renders_the_json_text_of_what_its_path_selected() {
    assert_rows("mapping-template-absent-json-path", ROWS).await;
}
