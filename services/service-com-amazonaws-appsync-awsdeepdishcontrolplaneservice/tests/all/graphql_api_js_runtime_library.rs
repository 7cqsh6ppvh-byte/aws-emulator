// SPDX-License-Identifier: CC0-1.0

//! The APPSYNC_JS RUNTIME a GraphQL API's resolvers run in, driven over the addresses the API
//! publishes.
//!
//! The rules these cases assert, each one level above the recorded case they came from:
//!
//! > The `util` namespace an APPSYNC_JS resolver reaches publishes every family the AppSync
//! > resolver-utility reference declares — the scalar helpers, `util.str`, `util.math`,
//! > `util.list`, `util.map`, `util.time`, `util.transform` and `util.http` — and each helper
//! > computes through the service's ONE reading of it, the very library a VELOCITY template
//! > calls, so one helper answers one thing in either language.
//!
//! > The `data` a resolver's own error helpers carry is CUT to the fields the query selected
//! > of the field the error is about, under the response keys the query used, while the
//! > `errorInfo` beside it is reported whole.
//!
//! > `util.unauthorized()` reports the field being resolved under the type that DECLARES it,
//! > at the path the query addressed that field by.
//!
//! > `runtime.earlyReturn(value)` in a pipeline FUNCTION ends that function and the pipeline
//! > carries on; the same call naming the END action ends the PIPELINE, after which no later
//! > function runs and the resolver's own response handler answers over that value.
//!
//! > A resolver STATES the fields of the HTTP response its result travels in, and the response
//! > carries them; a field the resolver may not state is not carried and is reported beside
//! > the field's own value, which still resolves.
//!
//! > A mapping template that renders no JSON document fails its field with the class AppSync
//! > names a mapping-template failure by, and every error entry of a result carries the class
//! > it is of.
//!
//! > A real-time `start` naming a subscription field the schema does not declare is a GraphQL
//! > VALIDATION failure of the document, reported in the frame's own errors.
//!
//! Every case is driven as a client drives it: over the socket `uris.GRAPHQL` or
//! `uris.REALTIME` names, carrying the API's own key.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    emulator, install_schema, try_post_answer, GRAPHQL_PATH,
};

/// The `runtime` a resolver defined by `code` names. Source: `AppSyncRuntime`'s own values
/// (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The local data source every step of this suite resolves against: `NONE` is "There is no
/// data source", so a request handler's own payload is the result.
const DATA_SOURCE: &str = "local";

/// The two halves of a unit resolver that computes its answer in the RESPONSE handler: the
/// request half hands the local data source nothing, so what the field answers is what the
/// expression under test produced.
fn computed(expression: &str) -> String {
    format!(
        "export function request(ctx) {{ return {{payload: null}}; }}\n\
         export function response(ctx) {{ return {expression}; }}\n"
    )
}

/// One row of the helper table: the expression a field's response handler answers, and the
/// value that field must carry once the `AWSJSON` text it travels as is parsed.
struct Helper {
    case: &'static str,
    field: &'static str,
    expression: String,
    expected: Value,
}

/// The helper rows.
///
/// Source of the names and of what each answers: the AppSync resolver-utility reference —
/// `util.math` (`roundNum`, `minVal`, `maxVal`), `util.str` (`normalize`, `toUpper`,
/// `toReplace`), `util.urlEncode` / `util.urlDecode`, `util.base64Encode` /
/// `util.base64Decode`, `util.escapeJavaScript`, `util.matches`, `util.time` (the epoch
/// conversions, the ISO 8601 pair and the patterned pair), `util.list` (`sortList`),
/// `util.map` (`copyAndRetainAllKeys`) and `util.transform` (the filter and the condition
/// expression). The rows span what the rule generalises over: the FAMILY and the helper within
/// it, the kind of value a helper is handed and answers (text, a number, a list, a map, a
/// document), the FORM an argument takes (a published normalization form and one the reference
/// publishes none of, an instant written at an offset and one written in UTC, a zone named by
/// its region and one named by its offset), the FRACTION of a second a reading leaves (a whole
/// second, one ending in a zero, one of a few milliseconds), and the direction a conversion
/// runs in.
fn helpers() -> Vec<Helper> {
    /// The instant every clock row converts, in milliseconds since the epoch.
    const INSTANT: i64 = 1_700_000_000_123;
    /// The same second with no fraction left on it.
    const INSTANT_WHOLE_SECOND: i64 = 1_700_000_000_000;
    /// A reading whose millisecond fraction ENDS in a zero, which a renderer that trims
    /// trailing zeros writes one digit short.
    const INSTANT_TRAILING_ZERO: i64 = 1_700_000_000_120;
    /// A reading of a few milliseconds past the second, whose fraction needs leading zeros.
    const INSTANT_FEW_MILLIS: i64 = 1_700_000_000_003;
    let row = |case: &'static str, field: &'static str, expression: String, expected: Value| {
        Helper {
            case,
            field,
            expression,
            expected,
        }
    };
    vec![
        row(
            "a number exactly between two integers, which rounds HALF UP",
            "roundedUp",
            "util.math.roundNum(2.5)".to_string(),
            json!(3),
        ),
        row(
            "a number below the half, which rounds down",
            "roundedDown",
            "util.math.roundNum(2.4)".to_string(),
            json!(2),
        ),
        row(
            "a NEGATIVE number exactly between two integers, which rounds half up too",
            "roundedNegativeHalf",
            "util.math.roundNum(-2.5)".to_string(),
            json!(-2),
        ),
        row(
            "a negative number below that half",
            "roundedNegative",
            "util.math.roundNum(-2.6)".to_string(),
            json!(-3),
        ),
        row(
            "the two bounds of a pair",
            "bounds",
            "[util.math.minVal(3.5, 7.25), util.math.maxVal(3.5, 7.25)]".to_string(),
            json!([3.5, 7.25]),
        ),
        row(
            "each published Unicode normalization form, and one the reference publishes none of",
            "forms",
            format!(
                "{{nfc: util.str.normalize('{}', 'nfc'), \
                   nfd: util.str.normalize('{}', 'NFD'), \
                   nfkc: util.str.normalize('{}', 'nfkc'), \
                   nfkd: util.str.normalize('{}', 'nfkd'), \
                   odd: util.str.normalize('{}', 'nfx')}}",
                "e\u{301}", "\u{e9}", "\u{fb01}", "\u{fb01}", "\u{e9}"
            ),
            json!({
                "nfc": "\u{e9}",
                "nfd": "e\u{301}",
                "nfkc": "fi",
                "nfkd": "fi",
                // A form the reference publishes none of normalizes nothing at all.
                "odd": "",
            }),
        ),
        row(
            "the string helpers over the same text",
            "text",
            "{upper: util.str.toUpper('MiXeD case'), \
              replaced: util.str.toReplace('hello world', 'world', 'there')}"
                .to_string(),
            json!({"upper": "MIXED CASE", "replaced": "hello there"}),
        ),
        row(
            "form encoding, and the decoding that undoes it",
            "form",
            "{encoded: util.urlEncode('a b&c=d'), decoded: util.urlDecode('a+b%26c%3Dd')}"
                .to_string(),
            json!({"encoded": "a+b%26c%3Dd", "decoded": "a b&c=d"}),
        ),
        row(
            "base64, and the decoding that undoes it",
            "base64",
            "{encoded: util.base64Encode('hi there'), \
              decoded: util.base64Decode('aGkgdGhlcmU=')}"
                .to_string(),
            json!({"encoded": "aGkgdGhlcmU=", "decoded": "hi there"}),
        ),
        row(
            "text escaped as a JavaScript literal carries it, and a pattern that matches",
            "escaped",
            "{escaped: util.escapeJavaScript('a\\nb'), \
              matched: util.matches('^p-[0-9]+$', 'p-100'), \
              unmatched: util.matches('^p-[0-9]+$', 'q-100')}"
                .to_string(),
            json!({"escaped": "a\\nb", "matched": true, "unmatched": false}),
        ),
        row(
            "the epoch readings of one instant, and the ISO 8601 text of it",
            "clock",
            format!(
                "{{iso: util.time.epochMilliSecondsToISO8601({INSTANT}), \
                   seconds: util.time.epochMilliSecondsToSeconds({INSTANT}), \
                   parsed: util.time.parseISO8601ToEpochMilliSeconds\
                     ('2023-11-14T22:13:20.123Z'), \
                   parsedAtAnOffset: util.time.parseISO8601ToEpochMilliSeconds\
                     ('2023-11-14T19:13:20.123-03:00')}}"
            ),
            json!({
                "iso": "2023-11-14T22:13:20.123Z",
                "seconds": 1_700_000_000_i64,
                "parsed": INSTANT,
                // The same instant written at an offset from UTC is the same reading.
                "parsedAtAnOffset": INSTANT,
            }),
        ),
        row(
            "the same instant laid out by a pattern, in UTC, in a region and at an offset",
            "patterned",
            format!(
                "{{utc: util.time.epochMilliSecondsToFormatted({INSTANT}, \
                     'yyyy-MM-dd HH:mm:ss'), \
                   region: util.time.epochMilliSecondsToFormatted({INSTANT}, \
                     'yyyy-MM-dd HH:mm:ss', 'Asia/Kolkata'), \
                   offset: util.time.epochMilliSecondsToFormatted({INSTANT}, \
                     'yyyy-MM-dd HH:mm:ssZ', '+02:00'), \
                   quoted: util.time.epochMilliSecondsToFormatted({INSTANT}, \
                     \"yyyy '%Q at' HH\"), \
                   parsed: util.time.parseFormattedToEpochMilliSeconds\
                     ('2023-11-15 03:43:20', 'yyyy-MM-dd HH:mm:ss', 'Asia/Kolkata')}}"
            ),
            json!({
                "utc": "2023-11-14 22:13:20",
                // Asia/Kolkata stood five and a half hours east of UTC at that instant.
                "region": "2023-11-15 03:43:20",
                "offset": "2023-11-15 00:13:20+0200",
                // Text in single quotes is the pattern's own, whatever it carries.
                "quoted": "2023 %Q at 22",
                "parsed": 1_700_000_000_000_i64,
            }),
        ),
        row(
            "a list sorted and a map narrowed to the keys named",
            "collections",
            "{sorted: util.list.sortList([3, 1, 2], false, ''), \
              kept: util.map.copyAndRetainAllKeys({a: 1, b: 2, c: 3}, ['b', 'c'])}"
                .to_string(),
            json!({"sorted": [1, 2, 3], "kept": {"b": 2, "c": 3}}),
        ),
        row(
            "the filter and the condition expression a stated object comes to, as JSON text",
            "expressions",
            "{filterIsText: typeof util.transform.toDynamoDBFilterExpression(\
                {status: {eq: 'ready'}}) === 'string', \
              filter: JSON.parse(util.transform.toDynamoDBFilterExpression(\
                {status: {eq: 'ready'}})), \
              condition: JSON.parse(util.transform.toDynamoDBConditionExpression(\
                {version: {eq: 3}}))}"
                .to_string(),
            json!({
                "filterIsText": true,
                "filter": {
                    "expression": "(#status = :status_eq)",
                    "expressionNames": {"#status": "status"},
                    "expressionValues": {":status_eq": {"S": "ready"}},
                },
                "condition": {
                    "expression": "(#version = :version_eq)",
                    "expressionNames": {"#version": "version"},
                    "expressionValues": {":version_eq": {"N": 3}},
                },
            }),
        ),
        row(
            "the ISO 8601 text of readings whose fraction of the second differs",
            "precision",
            format!(
                "{{whole: util.time.epochMilliSecondsToISO8601({INSTANT_WHOLE_SECOND}), \
                   trailingZero: util.time.epochMilliSecondsToISO8601({INSTANT_TRAILING_ZERO}), \
                   leadingZeros: util.time.epochMilliSecondsToISO8601({INSTANT_FEW_MILLIS}), \
                   parsedWhole: util.time.parseISO8601ToEpochMilliSeconds\
                     ('2023-11-14T22:13:20.000Z'), \
                   parsedTrailingZero: util.time.parseISO8601ToEpochMilliSeconds\
                     ('2023-11-14T22:13:20.120Z')}}"
            ),
            // The reference writes an instant at MILLISECOND precision
            // (`util.time.nowISO8601`: "2018-02-06T19:01:35.749Z"), so the fraction carries
            // three digits whatever the reading's own last digits are — a whole second is
            // `.000` and a reading ending in a zero keeps it — and the text reads back as the
            // reading it was written from.
            json!({
                "whole": "2023-11-14T22:13:20.000Z",
                "trailingZero": "2023-11-14T22:13:20.120Z",
                "leadingZeros": "2023-11-14T22:13:20.003Z",
                "parsedWhole": INSTANT_WHOLE_SECOND,
                "parsedTrailingZero": INSTANT_TRAILING_ZERO,
            }),
        ),
    ]
}

#[tokio::test]
async fn every_util_family_the_runtime_publishes_answers_through_one_reading_of_it() {
    let rows = helpers();
    let router = emulator();
    let schema = format!(
        "schema {{ query: Query }}\n\ntype Query {{\n{}}}\n",
        rows.iter()
            .map(|row| format!("  {}: AWSJSON\n", row.field))
            .collect::<String>()
    );
    let api = create_api(&router, "families", &schema).await;
    for row in &rows {
        create_unit_resolver(
            &router,
            &api.api_id,
            "Query",
            row.field,
            &computed(&row.expression),
        )
        .await;
    }

    let case = "every published util family, in one request";
    let query = format!(
        "query {{\n{}}}",
        rows.iter()
            .map(|row| format!("  {}\n", row.field))
            .collect::<String>()
    );
    let (status, answered) = post_graphql(case, &api, &json!({"query": query})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an executed document is answered 200, got {status} and {answered}"
    );
    assert!(
        answered.get("errors").is_none(),
        "case {case:?}: every published helper answers a value, got {answered}"
    );
    for row in &rows {
        let carried = &answered["data"][row.field];
        let value: Value = carried
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or(Value::Null);
        assert_eq!(
            value, row.expected,
            "case {:?}: expected {} from {}, got {carried}",
            row.case, row.expected, row.expression
        );
    }
}

#[tokio::test]
async fn an_error_a_resolver_reports_cuts_its_data_to_the_selection_and_keeps_its_info_whole() {
    let router = emulator();
    let schema = "schema { query: Query }\n\
                  \n\
                  type Parcel {\n  sku: String\n  label: String\n  weight: Int\n}\n\
                  \n\
                  type Item {\n  id: ID\n  name: String\n}\n\
                  \n\
                  type Wallet {\n  balance: Int\n  owner: String\n}\n\
                  \n\
                  type Query {\n  flagged: Parcel\n  refused: Item\n  wallet: Wallet\n}\n";
    let api = create_api(&router, "envelope", schema).await;
    // A field that RESOLVES and appends an error beside its value, and one a `util.error`
    // refuses: the two helpers a resolver reports an error through, each handed a `data` wider
    // than any selection of the field and an `errorInfo` beside it.
    create_unit_resolver(
        &router,
        &api.api_id,
        "Query",
        "flagged",
        "export function request(ctx) { return {payload: null}; }\n\
         export function response(ctx) {\n  \
           util.appendError('parcel needs review', 'ParcelReview',\n    \
             {sku: 'p-100', label: 'flagged', weight: 99},\n    \
             {reason: 'manual-review', weight: 99});\n  \
           return {sku: 'p-100', label: 'flagged', weight: 99};\n\
         }\n",
    )
    .await;
    create_unit_resolver(
        &router,
        &api.api_id,
        "Query",
        "refused",
        "export function request(ctx) { return {payload: null}; }\n\
         export function response(ctx) {\n  \
           util.error('no such item', 'ItemGone', {id: 'sku-7', name: 'widget'},\n    \
             {reason: 'retired', name: 'widget'});\n\
         }\n",
    )
    .await;
    create_unit_resolver(
        &router,
        &api.api_id,
        "Query",
        "wallet",
        &computed("{balance: 1, owner: 'ada'}"),
    )
    .await;
    // The NESTED field a response handler refuses: the refusal names the field and the type
    // that declares it, and is reported at the path the query addressed it by.
    create_unit_resolver(
        &router,
        &api.api_id,
        "Wallet",
        "balance",
        "export function request(ctx) { return {payload: null}; }\n\
         export function response(ctx) { util.unauthorized(); }\n",
    )
    .await;

    /// One row: the document a client POSTs, the value it must answer under `data`, and the
    /// one error entry it must report — the path, the class, the message, the `data` cut to
    /// the selection and the `errorInfo` kept whole.
    struct Row {
        case: &'static str,
        query: &'static str,
        data: Value,
        entry: Value,
    }
    // The rows span what the rule generalises over: which helper reported the error
    // (`appendError` beside a value, `util.error` instead of one, `util.unauthorized`), how
    // WIDE the selection is (narrower than the data, as wide as it, one subfield), and whether
    // the query addressed the fields by their own names or by ALIASES.
    let rows: &[Row] = &[
        Row {
            case: "an appended error whose data is wider than the selection",
            query: "query { flagged { sku label } }",
            data: json!({"flagged": {"sku": "p-100", "label": "flagged"}}),
            entry: json!({
                "path": ["flagged"],
                "errorType": "ParcelReview",
                "message": "parcel needs review",
                "data": {"sku": "p-100", "label": "flagged"},
                "errorInfo": {"reason": "manual-review", "weight": 99},
            }),
        },
        Row {
            case: "the same error under a selection as wide as the data",
            query: "query { flagged { sku label weight } }",
            data: json!({"flagged": {"sku": "p-100", "label": "flagged", "weight": 99}}),
            entry: json!({
                "path": ["flagged"],
                "errorType": "ParcelReview",
                "message": "parcel needs review",
                "data": {"sku": "p-100", "label": "flagged", "weight": 99},
                "errorInfo": {"reason": "manual-review", "weight": 99},
            }),
        },
        Row {
            case: "the same error under a selection of one member",
            query: "query { flagged { label } }",
            data: json!({"flagged": {"label": "flagged"}}),
            entry: json!({
                "path": ["flagged"],
                "errorType": "ParcelReview",
                "message": "parcel needs review",
                "data": {"label": "flagged"},
                "errorInfo": {"reason": "manual-review", "weight": 99},
            }),
        },
        Row {
            case: "an error the resolver refused the field with",
            query: "query { refused { id } }",
            data: json!({"refused": Value::Null}),
            entry: json!({
                "path": ["refused"],
                "errorType": "ItemGone",
                "message": "no such item",
                "data": {"id": "sku-7"},
                "errorInfo": {"reason": "retired", "name": "widget"},
            }),
        },
        Row {
            case: "the same refusal addressed by aliases, which the cut data is keyed by",
            query: "query { gone: refused { ident: id } }",
            data: json!({"gone": Value::Null}),
            entry: json!({
                "path": ["gone"],
                "errorType": "ItemGone",
                "message": "no such item",
                "data": {"ident": "sku-7"},
                "errorInfo": {"reason": "retired", "name": "widget"},
            }),
        },
        Row {
            case: "a nested field a response handler refused, addressed by aliases",
            query: "query { high: wallet { funds: balance } }",
            data: json!({"high": {"funds": Value::Null}}),
            entry: json!({
                "path": ["high", "funds"],
                "errorType": "Unauthorized",
                "message": "Not Authorized to access balance on type Wallet",
            }),
        },
    ];

    for row in rows {
        let case = row.case;
        let (status, answered) = post_graphql(case, &api, &json!({"query": row.query})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an executed document is answered 200, got {status} and {answered}"
        );
        assert_eq!(
            answered["data"], row.data,
            "case {case:?}: expected {} under data, got {answered}",
            row.data
        );
        let reported = answered["errors"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected the one error of the field, got {answered}"
        );
        // The position in the document the selection was written at is reported beside
        // whatever else the entry carries, so it is read off rather than compared.
        let mut entry = reported[0].clone();
        let located = entry
            .as_object_mut()
            .and_then(|members| members.remove("locations"));
        assert_eq!(
            entry, row.entry,
            "case {case:?}: expected the entry {}, got {}",
            row.entry, reported[0]
        );
        assert!(
            located.is_some_and(|locations| locations[0]["line"].is_number()),
            "case {case:?}: an error about a selection states where it was written, got {}",
            reported[0]
        );
    }
}

#[tokio::test]
async fn an_early_return_naming_the_end_action_ends_the_pipeline() {
    let router = emulator();
    let schema = "schema { query: Query }\n\
                  \n\
                  type Query {\n  viaNext: String\n  viaEnd: String\n  viaAction: String\n}\n";
    let api = create_api(&router, "early-return", schema).await;
    // Every function of every pipeline writes its own step onto the trail the stash carries,
    // so what a client reads back SAYS which steps ran.
    let early = |options: &str| {
        format!(
            "import {{ runtime }} from '@aws-appsync/utils';\n\
             export function request(ctx) {{\n  \
               ctx.stash.trail = (ctx.stash.trail || []).concat('stop-request');\n  \
               runtime.earlyReturn({{trail: ctx.stash.trail}}{options});\n\
             }}\n\
             export function response(ctx) {{\n  \
               ctx.stash.trail = (ctx.stash.trail || []).concat('stop-response');\n  \
               return {{trail: ctx.stash.trail}};\n\
             }}\n"
        )
    };
    let appending = "export function request(ctx) {\n  \
                       ctx.stash.trail = (ctx.stash.trail || []).concat('append-request');\n  \
                       return {payload: null};\n\
                     }\n\
                     export function response(ctx) {\n  \
                       ctx.stash.trail = (ctx.stash.trail || []).concat('append-response');\n  \
                       return {trail: ctx.stash.trail};\n\
                     }\n";
    // The resolver's own response handler joins the trail it was handed, so a pipeline that
    // ended still answers through it.
    let resolver = "export function request(ctx) { ctx.stash.trail = []; return {}; }\n\
                    export function response(ctx) {\n  \
                      return (ctx.prev.result.trail || []).join('>');\n\
                    }\n";

    /// One row: the field, the options the early return names, and the trail the field must
    /// answer.
    struct Row {
        case: &'static str,
        field: &'static str,
        options: &'static str,
        trail: &'static str,
    }
    // The rows span what the rule generalises over: the ACTION the call names (none, which is
    // the default, and the END action) and the FORM it is named in (the options object the
    // call takes, and the action on its own).
    let rows: &[Row] = &[
        Row {
            case: "an early return naming no action, after which the pipeline carries on",
            field: "viaNext",
            options: "",
            trail: "stop-request>append-request>append-response",
        },
        Row {
            case: "an early return naming the END action, which ends the pipeline",
            field: "viaEnd",
            options: ", {nextAction: 'END'}",
            trail: "stop-request",
        },
        Row {
            case: "the same action named on its own",
            field: "viaAction",
            options: ", 'END'",
            trail: "stop-request",
        },
    ];
    for row in rows {
        let stopping = create_function(
            &router,
            &api.api_id,
            &format!("stop{}", row.field),
            &early(row.options),
        )
        .await;
        let appended =
            create_function(&router, &api.api_id, &format!("append{}", row.field), appending)
                .await;
        create_pipeline(
            &router,
            &api.api_id,
            row.field,
            &[stopping, appended],
            resolver,
        )
        .await;
    }

    for row in rows {
        let case = row.case;
        let query = format!("query {{ {} }}", row.field);
        let (status, answered) = post_graphql(case, &api, &json!({"query": query})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an executed document is answered 200, got {status} and {answered}"
        );
        assert!(
            answered.get("errors").is_none(),
            "case {case:?}: an early return resolves the field, got {answered}"
        );
        assert_eq!(
            answered["data"][row.field].as_str(),
            Some(row.trail),
            "case {case:?}: expected the trail {:?}, got {answered}",
            row.trail
        );
    }
}

#[tokio::test]
async fn a_resolver_states_the_response_fields_it_may_and_reports_the_ones_it_may_not() {
    let router = emulator();
    let schema = "schema { query: Query }\n\
                  \n\
                  type Query {\n  stamp(note: String!): String\n}\n";
    let api = create_api(&router, "response-headers", schema).await;
    // The restricted names the rows drive: one the HTTP layer itself owns and one under a
    // prefix AWS reserves. Source: the restricted response headers the `util.http` reference
    // publishes.
    create_unit_resolver(
        &router,
        &api.api_id,
        "Query",
        "stamp",
        "export function request(ctx) { return {payload: null}; }\n\
         export function response(ctx) {\n  \
           util.http.addResponseHeader('x-sim-note', ctx.args.note);\n  \
           util.http.addResponseHeaders({'x-sim-second': 'two', 'content-length': '7'});\n  \
           util.http.addResponseHeader('x-amz-sim-note', ctx.args.note);\n  \
           return 'stamped:' + ctx.args.note;\n\
         }\n",
    )
    .await;

    // The rows differ in the note the request carries, so every stated value is driven from
    // the REQUEST rather than from the resolver's text.
    for note in ["first", "second-note"] {
        let case = "a resolver stating the response's own fields";
        let (status, fields, answered) = post_graphql_answer(
            case,
            &api,
            &json!({"query": format!("query {{ stamp(note: \"{note}\") }}")}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?} for {note:?}: an executed document is answered 200, got {status} \
             and {answered}"
        );
        assert_eq!(
            answered["data"],
            json!({"stamp": format!("stamped:{note}")}),
            "case {case:?} for {note:?}: the field still resolves, got {answered}"
        );
        let carried = |name: &str| {
            fields
                .iter()
                .find(|(field, _)| field == name)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            (carried("x-sim-note"), carried("x-sim-second")),
            (Some(note.to_string()), Some("two".to_string())),
            "case {case:?} for {note:?}: the response carries the fields the resolver stated, \
             got {fields:?}"
        );
        assert_eq!(
            carried("x-amz-sim-note"),
            None,
            "case {case:?} for {note:?}: a field under a reserved prefix is not carried, got \
             {fields:?}"
        );
        assert_eq!(
            carried("content-length"),
            Some(answered.to_string().len().to_string()),
            "case {case:?} for {note:?}: a field the HTTP layer owns is the layer's own, got \
             {fields:?}"
        );
        let reported = answered["errors"].as_array().cloned().unwrap_or_default();
        let mut refusals: Vec<(String, String)> = reported
            .iter()
            .map(|entry| {
                (
                    entry["errorType"].as_str().unwrap_or_default().to_string(),
                    entry["message"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        refusals.sort();
        // Each denial names the field the call stated, under the class AppSync reports a
        // restricted response field by — the suite that states the rule over a span of names
        // is [`crate::graphql_api_util_helper_fidelity`].
        let denied = |name: &str| {
            (
                "ResponseHeaderError".to_string(),
                format!(
                    "The header name {name} is restricted and cannot be included as a custom \
                     header."
                ),
            )
        };
        let mut expected = vec![denied("content-length"), denied("x-amz-sim-note")];
        expected.sort();
        assert_eq!(
            refusals, expected,
            "case {case:?} for {note:?}: each field the resolver may not state is reported \
             under its own class and sentence, got {answered}"
        );
        for entry in &reported {
            assert_eq!(
                entry["path"],
                json!(["stamp"]),
                "case {case:?} for {note:?}: the refusal is reported under the field's own \
                 path, got {answered}"
            );
        }
    }
}

#[tokio::test]
async fn a_template_that_renders_no_json_document_fails_its_field_as_a_mapping_template() {
    let router = emulator();
    let schema = "schema { query: Query }\n\
                  \n\
                  type Query {\n  spliced(note: String!): String\n  \
                  splicedBack(note: String!): String\n  served(note: String!): String\n}\n";
    let api = create_api(&router, "mapping-template", schema).await;
    // The raw interpolation of a quoted argument renders text that is no JSON document, while
    // `$util.toJson` of the same argument serves it: one field per HALF of a step, and the
    // served field beside them.
    let templated: &[(&str, &str, &str)] = &[
        (
            "spliced",
            "{\"version\": \"2017-02-28\", \"payload\": {\"note\": $ctx.args.note}}",
            "$util.toJson($ctx.result.note)",
        ),
        (
            "splicedBack",
            "{\"version\": \"2017-02-28\", \"payload\": {\"note\": \"held\"}}",
            "{\"note\": $ctx.args.note}",
        ),
        (
            "served",
            "{\"version\": \"2017-02-28\", \"payload\": \
             {\"note\": $util.toJson($ctx.args.note)}}",
            "$util.toJson($ctx.result.note)",
        ),
    ];
    for (field, request, response) in templated {
        let (status, created) = appsync(
            &router,
            "POST",
            &format!("/v1/apis/{}/types/Query/resolvers", api.api_id),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": request,
                "responseMappingTemplate": response,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for {field} must answer 200, got {created}"
        );
    }

    // The rows differ along the half of the step that rendered the text and the note the
    // request carried: the failure is classified and worded the same way for each.
    for note in ["plain", "another note"] {
        for field in ["spliced", "splicedBack"] {
            let case = "a template that rendered no JSON document";
            let query = format!(
                "query {{ {field}(note: \"{note}\") served(note: \"{note}\") }}"
            );
            let (status, answered) = post_graphql(case, &api, &json!({"query": query})).await;
            assert_eq!(
                status, 200,
                "case {case:?} for {field}/{note:?}: a field that did not resolve is still a \
                 200 result, got {status} and {answered}"
            );
            assert_eq!(
                answered["data"]["served"].as_str(),
                Some(note),
                "case {case:?} for {field}/{note:?}: the served field still resolves, got \
                 {answered}"
            );
            let reported = answered["errors"].as_array().cloned().unwrap_or_default();
            assert_eq!(
                reported.len(),
                1,
                "case {case:?} for {field}/{note:?}: expected the one error of the field, got \
                 {answered}"
            );
            let entry = &reported[0];
            assert_eq!(
                (
                    entry["errorType"].as_str(),
                    entry["message"].as_str(),
                    entry["path"].clone(),
                ),
                (
                    Some("MappingTemplate"),
                    Some("Unable to parse the JSON document"),
                    json!([field]),
                ),
                "case {case:?} for {field}/{note:?}: expected the classified \
                 mapping-template failure, got {answered}"
            );
            // Every error about a selection states where in the document it was written, and
            // the source that position is counted in.
            assert_eq!(
                (
                    entry["locations"][0]["line"].as_u64(),
                    entry["locations"][0]["sourceName"].clone(),
                    entry["locations"].as_array().map(Vec::len),
                ),
                (Some(1), Value::Null, Some(1)),
                "case {case:?} for {field}/{note:?}: expected the one position of the \
                 selection, got {answered}"
            );
        }
    }
}

#[tokio::test]
async fn a_start_on_a_subscription_field_the_schema_does_not_declare_is_a_validation_failure() {
    let router = emulator();
    let schema = "schema { query: Query, mutation: Mutation, subscription: Subscription }\n\
                  \n\
                  type Query {\n  probe: String\n}\n\
                  \n\
                  type Mutation {\n  write(note: String!): String\n}\n\
                  \n\
                  type Subscription {\n  onWrite: String\n}\n";
    let api = create_api(&router, "subscription-validation", schema).await;

    let case = "a subscriber starting on undeclared fields";
    let mut socket =
        crate::graphql_api_realtime_endpoint::connected_with_key(case, &api.realtime, &api.api_key)
            .await;
    // The rows differ along the FIELD the start names: two the schema does not declare, whose
    // names and whose reported path come from the request, and the declared one beside them.
    for field in ["onErase", "onPurge"] {
        let start = json!({
            "id": format!("start-{field}"),
            "type": "start",
            "payload": {"data": json!({"query": format!("subscription {{ {field} }}")}).to_string()},
        });
        let frame = crate::graphql_api_realtime_endpoint::exchange(case, &mut socket, &start)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: a start must be answered a frame"));
        assert_eq!(
            (
                frame["type"].as_str(),
                frame.pointer("/payload/errors").cloned(),
            ),
            (
                Some("error"),
                Some(json!([{
                    "message": format!(
                        "Validation error of type FieldUndefined: Field '{field}' in type \
                         'Subscription' is undefined @ '{field}'"
                    ),
                }])),
            ),
            "case {case:?} for {field}: expected the GraphQL validation failure of the \
             document, got {frame}"
        );
    }
    let declared = json!({
        "id": "start-declared",
        "type": "start",
        "payload": {"data": json!({"query": "subscription { onWrite }"}).to_string()},
    });
    let frame = crate::graphql_api_realtime_endpoint::exchange(case, &mut socket, &declared)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: a start must be answered a frame"));
    assert_eq!(
        frame["type"].as_str(),
        Some("start_ack"),
        "case {case:?}: a start on a declared field is acknowledged, got {frame}"
    );
}

/// One created GraphQL API: its id, the addresses its two endpoints are served on, and a live
/// API key.
struct GraphqlApi {
    api_id: String,
    graphql: String,
    realtime: String,
    api_key: String,
}

/// Create one API with an API key, install `schema` and the local data source, and read the
/// addresses the API publishes.
async fn create_api(router: &MultiServiceRouter, name: &str, schema: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("js-runtime-{name}"),
            "authenticationType": "API_KEY",
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(api, "GRAPHQL");
    let realtime = crate::graphql_api_endpoint_dns_records::published_authority(api, "REALTIME");
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {key}");
    install_schema(router, &api_id, schema).await;
    let (status, source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    GraphqlApi {
        api_id,
        graphql,
        realtime,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// Attach one APPSYNC_JS unit resolver defined by `code` to `field` of `type_name`.
async fn create_unit_resolver(
    router: &MultiServiceRouter,
    api_id: &str,
    type_name: &str,
    field: &str,
    code: &str,
) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
        Some(json!({
            "fieldName": field,
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "code": code,
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for {type_name}.{field} must answer 200, got {created}"
    );
}

/// Create one pipeline function defined by `code`, answering the id a pipeline names it by.
async fn create_function(
    router: &MultiServiceRouter,
    api_id: &str,
    name: &str,
    code: &str,
) -> String {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(json!({
            "name": name,
            "dataSourceName": DATA_SOURCE,
            "code": code,
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateFunction {name} must answer 200, got {created}"
    );
    created["functionConfiguration"]["functionId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Attach a `PIPELINE` resolver over `functions` to `field`, defined by `code`.
async fn create_pipeline(
    router: &MultiServiceRouter,
    api_id: &str,
    field: &str,
    functions: &[String],
    code: &str,
) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Query/resolvers"),
        Some(json!({
            "fieldName": field,
            "kind": "PIPELINE",
            "pipelineConfig": {"functions": functions},
            "code": code,
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for {field} must answer 200, got {created}"
    );
}

/// POST one GraphQL document to the address the API published, carrying its own key.
async fn post_graphql(case: &str, api: &GraphqlApi, body: &Value) -> (u16, Value) {
    let (status, _fields, document) = post_graphql_answer(case, api, body).await;
    (status, document)
}

/// The same, answering the response's own FIELDS as well.
async fn post_graphql_answer(
    case: &str,
    api: &GraphqlApi,
    body: &Value,
) -> (u16, Vec<(String, String)>, Value) {
    try_post_answer(
        case,
        &api.graphql,
        GRAPHQL_PATH,
        "POST",
        body,
        &[("x-api-key", api.api_key.as_str())],
    )
    .await
    .unwrap_or_else(|| {
        panic!(
            "case {case:?}: the published GraphQL endpoint {:?} must answer this request",
            api.graphql
        )
    })
}
