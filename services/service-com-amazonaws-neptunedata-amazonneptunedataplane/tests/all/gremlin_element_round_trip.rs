// SPDX-License-Identifier: CC0-1.0

//! `ExecuteGremlinQuery`: the ELEMENT a traversal answers carries what the graph holds for
//! it, over the write-then-read round trip, end to end over HTTP.
//!
//! The rule under test: an element a traversal answers is written in the GraphSON 3.0
//! element form — its identity AND the properties the graph holds for it — so a property a
//! traversal wrote is on the element that traversal answers and on the element every later
//! traversal answers, and an element carrying no property is written without the member at
//! all. A vertex's `properties` is a map keyed by property name whose values are LISTS of
//! `g:VertexProperty` (`id`, `value`, `label`), and an edge's is keyed the same way with one
//! single-valued `g:Property` (`key`, `value`) per key.
//! Source for the form: the Apache TinkerPop GraphSON 3.0 element encoding Neptune's Gremlin
//! endpoint answers in; `smithy_query(query="operation", operation="ExecuteGremlinQuery")`
//! models the answer's `result` as an unconstrained `Document`.
//!
//! The suites beside this one in `tests/all/neptune_data_plane.rs` assert the same form over
//! elements seeded straight into the store. Here NOTHING is seeded: every property is
//! written by a traversal through the endpoint, so each case proves the round trip a client
//! takes — write with `addV()`/`property()`, then read the element back.
//!
//! The table spans what the rule generalises over: how many properties the element carries
//! (none, one, several), the TYPE of each value (text, 32-bit and 64-bit whole numbers, a
//! fraction, a boolean), whether a property holds one value or several, and whether the
//! property was written by the traversal that added the element or by a later one.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_neptunedata_amazonneptunedataplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service. `neptune-db` is neptunedata's sigv4
/// signing name, and it is what routes a request to this service.
const SIGNED_FOR_NEPTUNE_DB: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/neptune-db/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// One emulator: a router carrying only this service, over one shared engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

/// `ExecuteGremlinQuery` is `POST /gremlin` with the traversal in the body member `gremlin`.
/// Source: smithy_query(query="operation", operation="ExecuteGremlinQuery") — the http
/// binding and the member's `jsonName`.
async fn execute_gremlin(router: &MultiServiceRouter, query: &str) -> Answer {
    let payload = json!({ "gremlin": query }).to_string();
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/gremlin")
        .header("host", "neptune-db.us-east-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_NEPTUNE_DB)
        .header("content-type", "application/json")
        .body(Bytes::from(payload))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "POST /gremlin answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// The results an answer carries: `result.data` is the typed GraphSON list of what the
/// traversal answered.
fn gremlin_data(answer: &Answer) -> Vec<Value> {
    answer.body["result"]["data"]["@value"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The one element `query` answers, after asserting the traversal was answered at all.
async fn one_element(router: &MultiServiceRouter, case: &str, query: &str) -> Value {
    let answer = execute_gremlin(router, query).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: {query:?} must be answered, got {} with body {:?}",
        answer.status, answer.body
    );
    let data = gremlin_data(&answer);
    assert_eq!(
        data.len(),
        1,
        "case {case:?}: {query:?} must answer exactly one element, got {:?}",
        answer.body["result"]
    );
    data.into_iter().next().unwrap_or(Value::Null)
}

/// The id the element `value` is addressed by.
fn element_id(case: &str, value: &Value) -> String {
    value["@value"]["id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: an answered element names the id it is addressed by, got {value:?}")
        })
        .to_string()
}

/// The GraphSON types a property value is written as: a whole number that is 32-bit, one
/// that is not, and a fraction. Source: the GraphSON 3.0 type system — the `g:` namespace
/// names the Java number types a value is written as.
fn graphson_int(value: i64) -> Value {
    json!({ "@type": "g:Int32", "@value": value })
}

fn graphson_long(value: i64) -> Value {
    json!({ "@type": "g:Int64", "@value": value })
}

fn graphson_double(value: f64) -> Value {
    json!({ "@type": "g:Double", "@value": value })
}

/// One property of a case: the key it is written under, the Gremlin literal the traversal
/// writes, and the GraphSON value (or values, for a property holding several) a client must
/// read back off the element.
struct PropertyCase {
    key: &'static str,
    literal: &'static str,
    written: Vec<Value>,
}

/// One case: the label the vertex is added with and the properties a traversal writes on it.
struct ElementCase {
    case: &'static str,
    label: &'static str,
    properties: Vec<PropertyCase>,
}

/// The rows. They differ along how many properties the element carries, the type of each
/// value and whether a property holds one value or several.
fn element_cases() -> Vec<ElementCase> {
    vec![
        ElementCase {
            case: "a vertex a traversal added carrying no property",
            label: "airport",
            properties: Vec::new(),
        },
        ElementCase {
            case: "one text property",
            label: "airport",
            properties: vec![PropertyCase {
                key: "code",
                literal: "'ANC'",
                written: vec![Value::from("ANC")],
            }],
        },
        ElementCase {
            case: "properties of several value types",
            label: "airport",
            properties: vec![
                PropertyCase {
                    key: "code",
                    literal: "'SEA'",
                    written: vec![Value::from("SEA")],
                },
                PropertyCase {
                    key: "elev",
                    literal: "433",
                    written: vec![graphson_int(433)],
                },
                PropertyCase {
                    key: "longest",
                    literal: "2500000000",
                    written: vec![graphson_long(2_500_000_000)],
                },
                PropertyCase {
                    key: "lat",
                    literal: "47.449",
                    written: vec![graphson_double(47.449)],
                },
                PropertyCase {
                    key: "international",
                    literal: "true",
                    written: vec![Value::Bool(true)],
                },
            ],
        },
        ElementCase {
            case: "a property holding several values",
            label: "continent",
            properties: vec![
                PropertyCase {
                    key: "iata",
                    literal: "['PDX','KPDX']",
                    written: vec![Value::from("PDX"), Value::from("KPDX")],
                },
                PropertyCase {
                    key: "code",
                    literal: "'NA'",
                    written: vec![Value::from("NA")],
                },
            ],
        },
    ]
}

/// The traversal that adds `case`'s vertex with every property of the case written on it.
fn write_traversal(case: &ElementCase) -> String {
    let mut traversal = format!("g.addV('{}')", case.label);
    for property in &case.properties {
        traversal.push_str(&format!(
            ".property('{}',{})",
            property.key, property.literal
        ));
    }
    traversal
}

/// Every property id the vertex `value` reports, after asserting that each property of
/// `case` is written as the GraphSON 3.0 vertex form carries one: under its own key, as a
/// list of `g:VertexProperty`, each carrying the value, the property name as its label and
/// an id of the 32-bit type.
fn asserted_vertex_properties(case: &ElementCase, value: &Value) -> Vec<i64> {
    let mut ids = Vec::new();
    let held = &value["@value"]["properties"];
    if case.properties.is_empty() {
        assert!(
            held.is_null(),
            "case {:?}: an element carrying no property is answered without the member, got \
             {value:?}",
            case.case
        );
        return ids;
    }
    let written = held.as_object().unwrap_or_else(|| {
        panic!(
            "case {:?}: properties is a map keyed by property name, got {value:?}",
            case.case
        )
    });
    assert_eq!(
        written.len(),
        case.properties.len(),
        "case {:?}: every property the traversal wrote is reported and no other, got {value:?}",
        case.case
    );
    for property in &case.properties {
        let entries = written
            .get(property.key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            entries.len(),
            property.written.len(),
            "case {:?}: {} carries {} value(s), got {entries:?}",
            case.case,
            property.key,
            property.written.len()
        );
        for (entry, expected) in entries.iter().zip(&property.written) {
            assert_eq!(
                entry["@type"].as_str(),
                Some("g:VertexProperty"),
                "case {:?}: {} is written as a typed vertex property, got {entry:?}",
                case.case,
                property.key
            );
            assert_eq!(
                &entry["@value"]["value"],
                expected,
                "case {:?}: {} carries the value the traversal wrote, expected {expected:?}, \
                 got {entry:?}",
                case.case,
                property.key
            );
            assert_eq!(
                entry["@value"]["label"].as_str(),
                Some(property.key),
                "case {:?}: a vertex property's label is its own name, got {entry:?}",
                case.case
            );
            assert_eq!(
                entry["@value"]["id"]["@type"].as_str(),
                Some("g:Int32"),
                "case {:?}: {} carries an id of the 32-bit type, got {entry:?}",
                case.case,
                property.key
            );
            let id = entry["@value"]["id"]["@value"].as_i64().unwrap_or(-1);
            assert!(
                id >= 0,
                "case {:?}: {} carries a non-negative id, got {entry:?}",
                case.case,
                property.key
            );
            ids.push(id);
        }
    }
    ids
}

#[tokio::test]
async fn a_vertex_carries_the_properties_a_write_traversal_left_on_it() {
    let mut reported: Vec<i64> = Vec::new();
    for case in element_cases() {
        // Each row starts from an empty graph, so what the read answers can only come from
        // what the write traversal stored.
        let router = router();
        let written = one_element(&router, case.case, &write_traversal(&case)).await;
        assert_eq!(
            written["@type"].as_str(),
            Some("g:Vertex"),
            "case {:?}: the added element is answered as a typed vertex, got {written:?}",
            case.case
        );
        assert_eq!(
            written["@value"]["label"].as_str(),
            Some(case.label),
            "case {:?}: the vertex carries the label it was added with, got {written:?}",
            case.case
        );
        // The element the WRITING traversal answers already carries what it wrote.
        reported.extend(asserted_vertex_properties(&case, &written));

        // And so does the element a LATER traversal answers, by id and by label: the same
        // GraphSON, which is what a client reading the element back deserializes.
        let id = element_id(case.case, &written);
        for read in [
            format!("g.V('{id}')"),
            format!("g.V().hasLabel('{}')", case.label),
        ] {
            let again = one_element(&router, case.case, &read).await;
            assert_eq!(
                again, written,
                "case {:?}: {read:?} must answer the same element the write answered, got \
                 {again:?}",
                case.case
            );
        }
    }

    // No two properties of these graphs are reported under one id.
    let minted = reported.len();
    reported.sort_unstable();
    reported.dedup();
    assert_eq!(
        reported.len(),
        minted,
        "each property carries an id of its own, {minted} properties carry {} ids",
        reported.len()
    );
}

#[tokio::test]
async fn a_property_a_later_traversal_writes_is_carried_on_the_element() {
    let router = router();
    let added = one_element(&router, "a vertex with no property yet", "g.addV('airport')").await;
    let id = element_id("a vertex with no property yet", &added);
    assert!(
        added["@value"]["properties"].is_null(),
        "a vertex nothing wrote a property on is answered without the member, got {added:?}"
    );

    // The rows differ along what the later write does: it sets a key the element does not
    // carry, adds a second key, then replaces the value under a key it already carries —
    // `property()` writes with the single cardinality, which replaces.
    let cases: [(&str, &str, Value); 3] = [
        (
            "a key the element does not carry yet",
            "code",
            Value::from("SEA"),
        ),
        ("a second key beside it", "elev", graphson_int(433)),
        (
            "a key the element already carries, written again",
            "code",
            Value::from("PDX"),
        ),
    ];

    let mut first_ids: Vec<(String, i64)> = Vec::new();
    let mut expected: Vec<(&str, Value)> = Vec::new();
    for (case, key, value) in cases {
        let literal = match &value {
            Value::String(text) => format!("'{text}'"),
            typed => typed["@value"].to_string(),
        };
        let written = one_element(
            &router,
            case,
            &format!("g.V('{id}').property('{key}',{literal})"),
        )
        .await;
        if let Some(slot) = expected.iter_mut().find(|(held, _)| *held == key) {
            slot.1 = value.clone();
        } else {
            expected.push((key, value.clone()));
        }

        for element in [&written, &one_element(&router, case, &format!("g.V('{id}')")).await] {
            let held = &element["@value"]["properties"];
            assert_eq!(
                held.as_object().map(serde_json::Map::len),
                Some(expected.len()),
                "case {case:?}: the element carries the {} property/properties written on it, \
                 got {element:?}",
                expected.len()
            );
            for (held_key, held_value) in &expected {
                let entries = held[held_key].as_array().cloned().unwrap_or_default();
                assert_eq!(
                    entries.len(),
                    1,
                    "case {case:?}: {held_key} is written once, because a value written again \
                     replaces the one before it, got {element:?}"
                );
                assert_eq!(
                    &entries[0]["@value"]["value"],
                    held_value,
                    "case {case:?}: {held_key} carries the value last written, expected \
                     {held_value:?}, got {element:?}"
                );
            }
        }

        // The id a property is reported under does not change when its value is rewritten:
        // it is the same property of the same element.
        let reported = held_property_id(&written, key);
        if let Some((_, before)) = first_ids.iter().find(|(held, _)| held == key) {
            assert_eq!(
                reported, *before,
                "case {case:?}: {key} keeps the id it was reported under, expected {before}, \
                 got {reported}"
            );
        } else {
            first_ids.push((key.to_string(), reported));
        }
    }
}

/// One edge case: the properties the writing traversal sets on the edge, and the GraphSON
/// value a client must read back under each key.
struct EdgeCase {
    case: &'static str,
    writes: &'static str,
    expected: Vec<(&'static str, Value)>,
}

/// The id the vertex `element` reports for the property `key`.
fn held_property_id(element: &Value, key: &str) -> i64 {
    element["@value"]["properties"][key][0]["@value"]["id"]["@value"]
        .as_i64()
        .unwrap_or_else(|| panic!("the property {key} is reported with an id, got {element:?}"))
}

#[tokio::test]
async fn an_edge_carries_the_properties_a_write_traversal_left_on_it() {
    let router = router();
    let from = element_id(
        "the node the edge leaves",
        &one_element(&router, "the node the edge leaves", "g.addV('airport')").await,
    );
    let to = element_id(
        "the node the edge enters",
        &one_element(&router, "the node the edge enters", "g.addV('airport')").await,
    );

    // The two rows differ along whether the writing traversal set a property on the edge:
    // an edge carrying none is written without the member, and one carrying properties
    // carries a single-valued `g:Property` per key.
    let cases = vec![
        EdgeCase {
            case: "an edge carrying no property",
            writes: "",
            expected: Vec::new(),
        },
        EdgeCase {
            case: "an edge carrying properties of two value types",
            writes: ".property('dist',1448).property('carrier','AS')",
            expected: vec![("dist", graphson_int(1448)), ("carrier", Value::from("AS"))],
        },
    ];

    for EdgeCase {
        case,
        writes,
        expected,
    } in cases
    {
        let query = format!("g.V('{from}').addE('route').to(__.V('{to}')){writes}");
        let written = one_element(&router, case, &query).await;
        assert_eq!(
            written["@type"].as_str(),
            Some("g:Edge"),
            "case {case:?}: the added element is answered as a typed edge, got {written:?}"
        );
        let id = element_id(case, &written);
        let read = one_element(&router, case, &format!("g.E('{id}')")).await;
        assert_eq!(
            read, written,
            "case {case:?}: the edge read back is the same GraphSON the write answered, got \
             {read:?}"
        );

        let held = &read["@value"]["properties"];
        if expected.is_empty() {
            assert!(
                held.is_null(),
                "case {case:?}: an edge carrying no property is answered without the member, \
                 got {read:?}"
            );
            continue;
        }
        assert_eq!(
            held.as_object().map(serde_json::Map::len),
            Some(expected.len()),
            "case {case:?}: every property the traversal wrote is reported and no other, got \
             {read:?}"
        );
        for (key, value) in expected {
            assert_eq!(
                &held[key],
                &json!({ "@type": "g:Property", "@value": { "key": key, "value": value } }),
                "case {case:?}: {key} is written as a typed edge property carrying the value \
                 the traversal wrote, got {read:?}"
            );
        }
    }
}
