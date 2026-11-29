// SPDX-License-Identifier: CC0-1.0

//! The SHAPE of the event object a `TestFunction` result reports, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! `TestResult$FunctionOutput` is "the event object returned by the function", documented by
//! the structure of that event object — so WHICH members the reported request or response
//! object states is decided by that structure rather than by what one run happened to put a
//! value in: the reported object states every map member the structure defines on its kind,
//! with the empty object for one the run stated no value for, and the values the run did state
//! exactly as it returned them.
//!
//! A client that parses the result to check a function under test indexes those members
//! directly, so a member the service dropped because the run set nothing in it reads as a
//! function whose handling of that part of the event is broken.
//!
//! The rows differ along everything the rule generalises over: which KIND of object the run
//! returned (a request and a response), which of the defined members it stated (none of them,
//! some of them, every one of them), how many values it put in one (none, one, several) and
//! whether the object was built by the function or is the one the event object carried.

use ::serde_json::Value as Json;
use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer};
use crate::function_lifecycle::{create_function, Create};
use crate::function_test_run::{test_function, VIEWER_REQUEST_EVENT, VIEWER_RESPONSE_EVENT};

/// The member a returned REQUEST object is reported under, and the one a returned RESPONSE
/// object is reported under. Spelled out here rather than read from the crate, so a wrong
/// constant in the crate cannot make these assertions pass.
const REQUEST_MEMBER: &str = "request";
const RESPONSE_MEMBER: &str = "response";

/// The members the event object's structure defines on a REQUEST object that carry a map of
/// named values: its query string, its headers and its cookies.
///
/// Source: "Event object structure" in the Amazon CloudFront Developer Guide, which is the
/// structure `TestResult$FunctionOutput` documents the returned object by
/// (`smithy_query(query="doc", shape="TestResult", member="FunctionOutput")`). Spelled out
/// here for the reason the two members above are.
const REQUEST_MAP_MEMBERS: [&str; 3] = ["querystring", "headers", "cookies"];

/// The members the same structure defines on a RESPONSE object that carry a map of named
/// values: its headers and its cookies (beside `statusCode` and `statusDescription`, which
/// are not maps).
const RESPONSE_MAP_MEMBERS: [&str; 2] = ["headers", "cookies"];

/// One run: the code a function was stored with, the event object it is handed, and the event
/// object the result must report.
struct Returned {
    case: &'static str,
    code: &'static str,
    /// The event object the request carries, as the JSON text a client submits.
    event: &'static str,
    /// Which member the returned object is reported under, which decides the members its kind
    /// defines.
    member: &'static str,
    /// The whole JSON document `FunctionOutput` must carry: the members the run stated, with
    /// their values as it returned them, and the empty object for every defined map member it
    /// stated none of.
    output: &'static str,
}

/// The runs the rule is asserted over.
fn returned_table() -> Vec<Returned> {
    vec![
        Returned {
            case: "a response the function built, which states headers and no cookies",
            code: "function handler(event) {\n\
                   \x20   return {\n\
                   \x20       statusCode: 302,\n\
                   \x20       statusDescription: 'Found',\n\
                   \x20       headers: { location: { value: 'https://example.org/moved' } }\n\
                   \x20   };\n\
                   }\n",
            event: VIEWER_REQUEST_EVENT,
            member: RESPONSE_MEMBER,
            output: r#"{"response":{"statusCode":302,"statusDescription":"Found",
                 "headers":{"location":{"value":"https://example.org/moved"}},"cookies":{}}}"#,
        },
        Returned {
            case: "a response that states nothing but a status code",
            code: "function handler(event) { return { statusCode: 404 }; }\n",
            event: VIEWER_REQUEST_EVENT,
            member: RESPONSE_MEMBER,
            output: r#"{"response":{"statusCode":404,"headers":{},"cookies":{}}}"#,
        },
        Returned {
            case: "a response that sets two cookies and no headers",
            code: "function handler(event) {\n\
                   \x20   return {\n\
                   \x20       statusCode: 200,\n\
                   \x20       cookies: {\n\
                   \x20           session: { value: 'opaque' },\n\
                   \x20           theme: { value: 'dark', attributes: 'Path=/' }\n\
                   \x20       }\n\
                   \x20   };\n\
                   }\n",
            event: VIEWER_REQUEST_EVENT,
            member: RESPONSE_MEMBER,
            output: r#"{"response":{"statusCode":200,"headers":{},
                 "cookies":{"session":{"value":"opaque"},
                 "theme":{"value":"dark","attributes":"Path=/"}}}}"#,
        },
        Returned {
            case: "a response that states every member its kind defines",
            code: "function handler(event) {\n\
                   \x20   return {\n\
                   \x20       statusCode: 301,\n\
                   \x20       statusDescription: 'Moved Permanently',\n\
                   \x20       headers: { location: { value: '/elsewhere' } },\n\
                   \x20       cookies: { seen: { value: '1' } }\n\
                   \x20   };\n\
                   }\n",
            event: VIEWER_REQUEST_EVENT,
            member: RESPONSE_MEMBER,
            output: r#"{"response":{"statusCode":301,"statusDescription":"Moved Permanently",
                 "headers":{"location":{"value":"/elsewhere"}},
                 "cookies":{"seen":{"value":"1"}}}}"#,
        },
        Returned {
            case: "a request the function built, which states nothing but a URI",
            code: "function handler(event) { return { uri: '/built' }; }\n",
            event: VIEWER_REQUEST_EVENT,
            member: REQUEST_MEMBER,
            output: r#"{"request":{"uri":"/built","querystring":{},"headers":{},
                 "cookies":{}}}"#,
        },
        Returned {
            case: "a request the function built with a query string and no headers or cookies",
            code: "function handler(event) {\n\
                   \x20   return {\n\
                   \x20       method: 'GET',\n\
                   \x20       uri: '/search',\n\
                   \x20       querystring: { q: { value: 'cookies' }, page: { value: '3' } }\n\
                   \x20   };\n\
                   }\n",
            event: VIEWER_REQUEST_EVENT,
            member: REQUEST_MEMBER,
            output: r#"{"request":{"method":"GET","uri":"/search",
                 "querystring":{"q":{"value":"cookies"},"page":{"value":"3"}},
                 "headers":{},"cookies":{}}}"#,
        },
        Returned {
            case: "the request the event object carried, which states every member already",
            code: "function handler(event) { return event.request; }\n",
            event: VIEWER_REQUEST_EVENT,
            member: REQUEST_MEMBER,
            output: r#"{"request":{"method":"GET","uri":"/old",
                 "querystring":{"page":{"value":"2"}},
                 "headers":{"host":{"value":"example.com"}},"cookies":{}}}"#,
        },
        Returned {
            case: "the response of a viewer-response event, with a cookie the function set",
            code: "function handler(event) {\n\
                   \x20   var response = event.response;\n\
                   \x20   response.cookies['visited'] = { value: 'yes' };\n\
                   \x20   return response;\n\
                   }\n",
            event: VIEWER_RESPONSE_EVENT,
            member: RESPONSE_MEMBER,
            output: r#"{"response":{"statusCode":200,"statusDescription":"OK",
                 "headers":{"content-type":{"value":"text/html"}},
                 "cookies":{"visited":{"value":"yes"}}}}"#,
        },
        Returned {
            case: "a request whose cookies the function emptied, which stays an empty map",
            code: "function handler(event) {\n\
                   \x20   var request = event.request;\n\
                   \x20   request.cookies = {};\n\
                   \x20   delete request.headers['host'];\n\
                   \x20   return request;\n\
                   }\n",
            event: VIEWER_REQUEST_EVENT,
            member: REQUEST_MEMBER,
            output: r#"{"request":{"method":"GET","uri":"/old",
                 "querystring":{"page":{"value":"2"}},"headers":{},"cookies":{}}}"#,
        },
    ]
}

/// The reported event object states every map member the event object's structure defines on
/// its kind — a request object's query string, headers and cookies; a response object's
/// headers and cookies — with the empty object where the run stated no value, and carries the
/// values the run did state exactly as it returned them.
#[tokio::test]
async fn a_reported_event_object_states_every_member_its_structure_defines() {
    let router = emulator();

    for (index, returned) in returned_table().into_iter().enumerate() {
        let case = returned.case;
        let name = format!("shape_{index}");
        let etag = create_one(&router, &name, returned.code).await;

        let answer = test_function(&router, &name, None, returned.event.as_bytes(), &etag).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected HTTP 200 from the test, got {} with {}",
            answer.status, answer.raw
        );
        let reported = function_output(&answer, case);

        // The members the run stated, with their values, and the empty object for every
        // defined map member it stated none of: the whole document, read as JSON.
        assert_eq!(
            reported,
            json(returned.output, case),
            "case {case}: expected the completed event object, got {reported}"
        );

        // The rule itself, asserted against the document rather than against the row's
        // literal: every map member the structure defines on this kind of object is there.
        let object = reported.get(returned.member).unwrap_or_else(|| {
            panic!(
                "case {case}: expected the returned object under {:?}, got {reported}",
                returned.member
            )
        });
        let defined: &[&str] = if returned.member == RESPONSE_MEMBER {
            &RESPONSE_MAP_MEMBERS
        } else {
            &REQUEST_MAP_MEMBERS
        };
        for member in defined {
            let value = object.get(member).unwrap_or_else(|| {
                panic!("case {case}: the reported object states no {member:?}: {reported}")
            });
            assert!(
                value.is_object(),
                "case {case}: expected {member:?} to be a map of named values, got {value}"
            );
        }
    }
}

/// A function whose own run FAILED produced no event object at all, so there is none to
/// complete: the result reports the empty JSON object, with no member of either kind invented
/// for it.
#[tokio::test]
async fn a_run_that_returned_no_event_object_reports_no_members_at_all() {
    let router = emulator();
    let name = "shape_no_object";
    let etag = create_one(
        &router,
        name,
        "function handler(event) { throw new Error('no object'); }\n",
    )
    .await;

    let answer = test_function(&router, name, None, VIEWER_REQUEST_EVENT.as_bytes(), &etag).await;
    assert_eq!(
        answer.status, 200,
        "a run that failed is still a run, got {} with {}",
        answer.status, answer.raw
    );
    let reported = function_output(&answer, "a run that returned no event object");
    assert_eq!(
        reported,
        json("{}", "a run that returned no event object"),
        "a run that produced no event object reports the empty object, got {reported}"
    );
}

/// The `FunctionOutput` member of the result, read as JSON.
fn function_output(answer: &Answer, case: &str) -> Json {
    let text = answer.root().text_at("FunctionOutput").unwrap_or_else(|| {
        panic!(
            "case {case}: the result carries no FunctionOutput: {}",
            answer.raw
        )
    });
    json(text, case)
}

/// `text` as JSON, or a panic naming the case: the member carries the JSON of the event object
/// the function returned, so it is compared as a document rather than as text — JSON member
/// order is not part of what a result reports.
fn json(text: &str, case: &str) -> Json {
    ::serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case}: expected JSON, got {text:?} ({error})"))
}

/// Create the function `name` with `code` and answer the version token of its `DEVELOPMENT`
/// stage, which is the version a test of that stage is checked against.
async fn create_one(router: &MultiServiceRouter, name: &str, code: &str) -> String {
    let create = Create {
        case: "a function whose reported event object is under test",
        name: name.to_string(),
        comment: "reports an event object".to_string(),
        runtime: "cloudfront-js-2.0",
        code: code.as_bytes().to_vec(),
        associations: Vec::new(),
        tags: Vec::new(),
    };
    let answer = create_function(router, &create.xml()).await;
    assert_eq!(
        answer.status, 201,
        "the create of {name} must answer HTTP 201, got {} with {}",
        answer.status, answer.raw
    );
    answer.header("etag").to_string()
}
