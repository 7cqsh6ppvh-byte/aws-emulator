// SPDX-License-Identifier: CC0-1.0

//! The `script` INGEST PROCESSOR and the pipelines an INDEX names of its own, driven over the
//! real wire path: a request addressed to the endpoint a domain published, through the
//! multi-service router, into the mounted service. What is asserted is what a client sees.
//!
//! Two rules, each over a SET of inputs rather than one recorded call:
//!
//! * a `script` processor RUNS the source the declaration carries over the document under
//!   `ctx`, so the document a write stores is the one the script left — and the simulate API,
//!   which runs the same processors, predicts exactly that. A source the engine cannot compile
//!   refuses the pipeline when it is DECLARED, and a source that raises over a document
//!   refuses that document's write;
//! * a write that names no pipeline is preprocessed by the pipeline the TARGET INDEX's own
//!   `index.default_pipeline` names, and the index's `index.final_pipeline` runs after
//!   whichever pipeline preprocessed the document — so a producer that names nothing still
//!   gets the index's own preprocessing, and `pipeline=_none` is what asks for none.
//!
//! Every expected document is computed in this suite from the one the write carried, so no
//! assertion repeats a value the emulator happened to answer. The control-plane harness comes
//! from [`super::domain_lifecycle`] and the data-plane dispatch from
//! [`super::domain_rest_data_plane`]; this suite adds no second copy of either.

use serde_json::{json, Value};

use super::domain_lifecycle::{Answer, Emulator};
use super::domain_rest_data_plane::{error_type, rest_prefixed};

/// Create the domain every case of this suite runs against.
async fn given_domain(emulator: &Emulator, domain: &str) {
    let created = emulator.create(json!({ "DomainName": domain })).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({domain:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
}

/// Declare one ingest pipeline and answer what the declaration came to.
async fn declare(emulator: &Emulator, domain: &str, id: &str, processors: Value) -> Answer {
    rest_prefixed(
        emulator,
        domain,
        "PUT",
        &format!("/_ingest/pipeline/{id}"),
        Some(json!({ "description": id, "processors": processors })),
    )
    .await
}

/// One script case: the script the pipeline declares, the document a write carries, and what
/// the script leaves — computed here from the document, so the expectation is the rule's and
/// not the emulator's.
struct ScriptRow {
    case: &'static str,
    id: &'static str,
    /// The `script` processor's own declaration.
    script: Value,
    source: Value,
    /// The document the processor leaves, computed from `source`.
    left: fn(&Value) -> Value,
}

/// The table: the shapes of script an ingest pipeline carries — arithmetic over the
/// document's own numbers, text built from its fields, a value scaled by the declaration's
/// own `params`, a branch, a nested field written, and a field removed.
fn script_rows() -> Vec<ScriptRow> {
    vec![
        ScriptRow {
            case: "arithmetic over two of the document's fields",
            id: "script-total",
            script: json!({ "script": {
                "lang": "painless",
                "source": "ctx.total = ctx.price * ctx.quantity",
            } }),
            source: json!({ "price": 3, "quantity": 4 }),
            left: |source| {
                let mut left = source.clone();
                let product = source["price"].as_i64().unwrap_or_default()
                    * source["quantity"].as_i64().unwrap_or_default();
                left["total"] = json!(product);
                left
            },
        },
        ScriptRow {
            case: "a square, which is the field read twice",
            id: "script-square",
            script: json!({ "script": {
                "source": "ctx.count_squared = ctx.count * ctx.count",
            } }),
            source: json!({ "count": 7 }),
            left: |source| {
                let mut left = source.clone();
                let count = source["count"].as_i64().unwrap_or_default();
                left["count_squared"] = json!(count * count);
                left
            },
        },
        ScriptRow {
            case: "a fraction, which leaves a non-integer value",
            id: "script-half",
            script: json!({ "script": { "source": "ctx.half = ctx.n / 2" } }),
            source: json!({ "n": 5 }),
            left: |source| {
                let mut left = source.clone();
                #[allow(clippy::cast_precision_loss)]
                let half = source["n"].as_i64().unwrap_or_default() as f64 / 2.0;
                left["half"] = json!(half);
                left
            },
        },
        ScriptRow {
            case: "text built from two of the document's fields",
            id: "script-label",
            script: json!({ "script": {
                "source": "ctx.label = ctx.first + \"-\" + ctx.last",
            } }),
            source: json!({ "first": "north", "last": "west" }),
            left: |source| {
                let mut left = source.clone();
                left["label"] = json!(format!(
                    "{}-{}",
                    source["first"].as_str().unwrap_or_default(),
                    source["last"].as_str().unwrap_or_default()
                ));
                left
            },
        },
        ScriptRow {
            case: "a value scaled by the declaration's own params",
            id: "script-params",
            script: json!({ "script": {
                "source": "ctx.scaled = ctx.value * params.factor",
                "params": { "factor": 3 },
            } }),
            source: json!({ "value": 6 }),
            left: |source| {
                let mut left = source.clone();
                left["scaled"] = json!(source["value"].as_i64().unwrap_or_default() * 3);
                left
            },
        },
        ScriptRow {
            case: "a branch, which is statements rather than one expression",
            id: "script-band",
            script: json!({ "script": {
                "source": "if (ctx.score > 50) { ctx.band = \"high\"; } else { \
                           ctx.band = \"low\"; }",
            } }),
            source: json!({ "score": 80 }),
            left: |source| {
                let mut left = source.clone();
                let band = if source["score"].as_i64().unwrap_or_default() > 50 {
                    "high"
                } else {
                    "low"
                };
                left["band"] = json!(band);
                left
            },
        },
        ScriptRow {
            case: "the same branch taking its other arm",
            id: "script-band-low",
            script: json!({ "script": {
                "source": "if (ctx.score > 50) { ctx.band = \"high\"; } else { \
                           ctx.band = \"low\"; }",
            } }),
            source: json!({ "score": 12 }),
            left: |source| {
                let mut left = source.clone();
                let band = if source["score"].as_i64().unwrap_or_default() > 50 {
                    "high"
                } else {
                    "low"
                };
                left["band"] = json!(band);
                left
            },
        },
        ScriptRow {
            case: "a nested object written onto the document",
            id: "script-nested",
            script: json!({ "script": {
                "source": "ctx.derived = { \"doubled\": ctx.n * 2 };",
            } }),
            source: json!({ "n": 9 }),
            left: |source| {
                let mut left = source.clone();
                left["derived"] =
                    json!({ "doubled": source["n"].as_i64().unwrap_or_default() * 2 });
                left
            },
        },
        ScriptRow {
            case: "a field removed by the script",
            id: "script-delete",
            script: json!({ "script": { "source": "delete ctx.secret;" } }),
            source: json!({ "message": "hello", "secret": "s" }),
            left: |source| {
                let mut left = source.clone();
                if let Some(members) = left.as_object_mut() {
                    members.remove("secret");
                }
                left
            },
        },
    ]
}

/// RULE: a `script` processor runs the caller's own source over the document under `ctx`, so
/// the document a write stores is the one the script left — and the simulate API, which runs
/// the same processors, predicts exactly that.
#[tokio::test]
async fn a_script_processor_runs_its_source_over_the_document() {
    let emulator = Emulator::new();
    let domain = "ingest-script";
    given_domain(&emulator, domain).await;

    for row in script_rows() {
        let case = row.case;
        let declared = declare(&emulator, domain, row.id, json!([row.script.clone()])).await;
        assert_eq!(
            (declared.status, declared.body["acknowledged"].clone()),
            (200, json!(true)),
            "case {case:?}: expected the pipeline to be declared, got {} with {:?}",
            declared.status,
            declared.body
        );
        let expected = (row.left)(&row.source);

        let simulated = rest_prefixed(
            &emulator,
            domain,
            "POST",
            &format!("/_ingest/pipeline/{}/_simulate", row.id),
            Some(json!({
                "docs": [{ "_index": "events", "_id": "1", "_source": row.source.clone() }]
            })),
        )
        .await;
        assert_eq!(
            simulated.status, 200,
            "case {case:?}: expected 200 from the simulate, got {} with {:?}",
            simulated.status, simulated.body
        );
        assert_eq!(
            simulated.body["docs"][0]["doc"]["_source"], expected,
            "case {case:?}: expected the simulate to predict {expected:?}, got {:?}",
            simulated.body
        );

        // The write through the same pipeline stores exactly what the simulate predicted. One
        // index per case, so a field one script leaves cannot settle a mapping another's
        // value would not fit.
        let index = format!("scripted-{}", row.id);
        let written = rest_prefixed(
            &emulator,
            domain,
            "PUT",
            &format!("/{index}/_doc/1?pipeline={}", row.id),
            Some(row.source.clone()),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case {case:?}: expected the write to be taken, got {} with {:?}",
            written.status, written.body
        );
        let stored = rest_prefixed(&emulator, domain, "GET", &format!("/{index}/_doc/1"), None)
            .await;
        assert_eq!(
            stored.body["_source"], expected,
            "case {case:?}: expected the stored source to be what the simulate predicted \
             ({expected:?}), got {:?}",
            stored.body
        );
    }
}

/// RULE: a `script` processor runs BESIDE the other processors of its pipeline, in the order
/// the pipeline declares them — so a script reads the values the processors before it left.
#[tokio::test]
async fn a_script_processor_reads_what_the_processors_before_it_left() {
    let emulator = Emulator::new();
    let domain = "ingest-script-chain";
    given_domain(&emulator, domain).await;

    let id = "script-chain";
    let declared = declare(
        &emulator,
        domain,
        id,
        json!([
            { "set": { "field": "ingested_by", "value": "pipeline" } },
            { "lowercase": { "field": "title" } },
            { "convert": { "field": "count", "type": "integer" } },
            { "script": {
                "lang": "painless",
                "source": "ctx.count_squared = ctx.count * ctx.count",
            } },
        ]),
    )
    .await;
    assert_eq!(
        declared.status, 200,
        "case \"a pipeline whose script follows a convert\": expected it to be declared, got \
         {} with {:?}",
        declared.status, declared.body
    );

    // The counts are driven over a range, so what is asserted is the arithmetic rather than
    // one recorded pair.
    for count in [0_i64, 1, 7, 12, 99] {
        let case = format!("count {count}");
        let source = json!({ "title": "MiXeD Case", "count": count.to_string() });
        let expected = json!({
            "title": "mixed case",
            "count": count,
            "count_squared": count * count,
            "ingested_by": "pipeline",
        });
        let simulated = rest_prefixed(
            &emulator,
            domain,
            "POST",
            &format!("/_ingest/pipeline/{id}/_simulate"),
            Some(json!({
                "docs": [{ "_index": "titles", "_id": "1", "_source": source.clone() }]
            })),
        )
        .await;
        assert_eq!(
            simulated.body["docs"][0]["doc"]["_source"], expected,
            "case {case:?}: expected the simulate to predict {expected:?}, got {:?}",
            simulated.body
        );
        let written = rest_prefixed(
            &emulator,
            domain,
            "PUT",
            &format!("/titles/_doc/{count}?pipeline={id}&refresh=true"),
            Some(source),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case {case:?}: expected the write to be taken, got {} with {:?}",
            written.status, written.body
        );
        let stored = rest_prefixed(
            &emulator,
            domain,
            "GET",
            &format!("/titles/_doc/{count}"),
            None,
        )
        .await;
        assert_eq!(
            stored.body["_source"], expected,
            "case {case:?}: expected the stored source to be {expected:?}, got {:?}",
            stored.body
        );
    }

    // The rewritten document is what a SEARCH of the index then matches: the lowercased
    // value is in the index, so an exact-term query for it on the field's own unanalysed
    // sub-field finds the document the write stored. The term is compared against what the
    // index holds for the field, so the whole value is asked of `title.keyword` rather than
    // of the analysed `title` — whose terms are the value's own tokens.
    let found = rest_prefixed(
        &emulator,
        domain,
        "POST",
        "/titles/_search",
        Some(json!({ "query": { "term": { "title.keyword": "mixed case" } } })),
    )
    .await;
    assert_eq!(
        found.body["hits"]["total"]["value"],
        json!(5),
        "case \"a term query for the rewritten title\": expected every rewritten document \
         matched, got {:?}",
        found.body["hits"]
    );
    // ... and the same value asked of the ANALYSED field matches nothing, because a term is
    // not analysed and the field indexes the value's tokens.
    let unanalysed = rest_prefixed(
        &emulator,
        domain,
        "POST",
        "/titles/_search",
        Some(json!({ "query": { "term": { "title": "mixed case" } } })),
    )
    .await;
    assert_eq!(
        unanalysed.body["hits"]["total"]["value"],
        json!(0),
        "case \"a term query for the rewritten title on the analysed field\": expected no \
         document matched, got {:?}",
        unanalysed.body["hits"]
    );
}

/// One pipeline-resolution case: the settings the index carries, the pipeline the write names,
/// and the fields the document must come out carrying.
struct ResolutionRow {
    case: &'static str,
    index: &'static str,
    /// The index settings a `PUT /{index}/_settings` writes before the document is written.
    settings: Value,
    /// The `pipeline` parameter the write names, where it names one.
    named: Option<&'static str>,
    /// The members the stored document must carry beside the one it was written with.
    added: Value,
}

/// The two pipelines the rows below resolve to: one tags the document as the index's default
/// preprocessing, the other as its final preprocessing.
const DEFAULT_PIPELINE: &str = "resolve-default";
const FINAL_PIPELINE: &str = "resolve-final";
const NAMED_PIPELINE: &str = "resolve-named";

/// The table: every way one write resolves the pipelines it is preprocessed by.
fn resolution_rows() -> Vec<ResolutionRow> {
    vec![
        ResolutionRow {
            case: "the index's own default pipeline, with the write naming none",
            index: "resolve-default-only",
            settings: json!({ "index": { "default_pipeline": DEFAULT_PIPELINE } }),
            named: None,
            added: json!({ "by_default": 1 }),
        },
        ResolutionRow {
            case: "the index's final pipeline, which runs after the default",
            index: "resolve-both",
            settings: json!({ "index": {
                "default_pipeline": DEFAULT_PIPELINE,
                "final_pipeline": FINAL_PIPELINE,
            } }),
            named: None,
            added: json!({ "by_default": 1, "by_final": 1 }),
        },
        ResolutionRow {
            case: "a pipeline the write names, which stands where the default would",
            index: "resolve-named",
            settings: json!({ "index": { "default_pipeline": DEFAULT_PIPELINE } }),
            named: Some(NAMED_PIPELINE),
            added: json!({ "by_name": 1 }),
        },
        ResolutionRow {
            case: "a pipeline the write names, with the index's final pipeline after it",
            index: "resolve-named-and-final",
            settings: json!({ "index": {
                "default_pipeline": DEFAULT_PIPELINE,
                "final_pipeline": FINAL_PIPELINE,
            } }),
            named: Some(NAMED_PIPELINE),
            added: json!({ "by_name": 1, "by_final": 1 }),
        },
        ResolutionRow {
            case: "_none, which asks for no default at all",
            index: "resolve-none",
            settings: json!({ "index": { "default_pipeline": DEFAULT_PIPELINE } }),
            named: Some("_none"),
            added: json!({}),
        },
        ResolutionRow {
            case: "an index naming no pipeline of its own",
            index: "resolve-plain",
            settings: json!({ "index": { "number_of_replicas": 0 } }),
            named: None,
            added: json!({}),
        },
    ]
}

/// RULE: a write that names no pipeline is preprocessed by the one the target index's
/// `index.default_pipeline` names, and the index's `index.final_pipeline` runs after whichever
/// pipeline preprocessed the document.
#[tokio::test]
async fn an_index_preprocesses_a_write_with_the_pipelines_it_names() {
    let emulator = Emulator::new();
    let domain = "ingest-resolution";
    given_domain(&emulator, domain).await;

    // Each pipeline's script marks the document with ITS OWN member, so what the stored
    // document carries says which pipelines ran and in which order.
    for (id, member) in [
        (DEFAULT_PIPELINE, "by_default"),
        (FINAL_PIPELINE, "by_final"),
        (NAMED_PIPELINE, "by_name"),
    ] {
        let declared = declare(
            &emulator,
            domain,
            id,
            json!([{ "script": { "source": format!("ctx.{member} = 1;") } }]),
        )
        .await;
        assert_eq!(
            declared.status, 200,
            "case \"declare {id}\": expected 200, got {} with {:?}",
            declared.status, declared.body
        );
    }

    for row in resolution_rows() {
        let case = row.case;
        let created = rest_prefixed(
            &emulator,
            domain,
            "PUT",
            &format!("/{}", row.index),
            Some(json!({ "settings": row.settings.clone() })),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the index create to be taken, got {} with {:?}",
            created.status, created.body
        );
        let written = rest_prefixed(
            &emulator,
            domain,
            "PUT",
            &match row.named {
                Some(named) => format!("/{}/_doc/1?pipeline={named}", row.index),
                None => format!("/{}/_doc/1", row.index),
            },
            Some(json!({ "message": "hello" })),
        )
        .await;
        assert_eq!(
            written.status, 201,
            "case {case:?}: expected the write to be taken, got {} with {:?}",
            written.status, written.body
        );
        let mut expected = json!({ "message": "hello" });
        for (member, value) in row.added.as_object().expect("the row's added members") {
            expected[member] = value.clone();
        }
        let stored = rest_prefixed(
            &emulator,
            domain,
            "GET",
            &format!("/{}/_doc/1", row.index),
            None,
        )
        .await;
        assert_eq!(
            stored.body["_source"], expected,
            "case {case:?}: expected the stored source to be {expected:?}, got {:?}",
            stored.body
        );
    }
}

/// RULE: the same resolution holds for a BULK item, which is preprocessed by the pipelines its
/// own target index names — so a bulk load and a single write cannot store different
/// documents.
#[tokio::test]
async fn a_bulk_item_is_preprocessed_by_its_own_indexs_pipelines() {
    let emulator = Emulator::new();
    let domain = "ingest-bulk-default";
    given_domain(&emulator, domain).await;

    let declared = declare(
        &emulator,
        domain,
        DEFAULT_PIPELINE,
        json!([{ "script": { "source": "ctx.doubled = ctx.n * 2;" } }]),
    )
    .await;
    assert_eq!(
        declared.status, 200,
        "case \"declare the default pipeline\": expected 200, got {} with {:?}",
        declared.status, declared.body
    );
    let created = rest_prefixed(
        &emulator,
        domain,
        "PUT",
        "/bulk-default",
        Some(json!({
            "settings": { "index": { "default_pipeline": DEFAULT_PIPELINE } }
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"create the index\": expected 200, got {} with {:?}",
        created.status, created.body
    );

    let counts = [1_i64, 2, 3, 11];
    let mut payload = String::new();
    for (at, n) in counts.iter().enumerate() {
        payload.push_str(&format!("{}\n", json!({ "index": { "_id": at.to_string() } })));
        payload.push_str(&format!("{}\n", json!({ "n": n })));
    }
    let loaded = super::domain_rest_data_plane::rest_payload(
        &emulator,
        super::domain_lifecycle::DEFAULT_ACCESS_KEY_ID,
        "es.us-east-1.amazonaws.com",
        "POST",
        &format!("/_aws/es/{domain}/bulk-default/_bulk"),
        payload,
    )
    .await;
    assert_eq!(
        (loaded.status, loaded.body["errors"].clone()),
        (200, json!(false)),
        "case \"a bulk load into an index with a default pipeline\": expected every item taken, \
         got {} with {:?}",
        loaded.status,
        loaded.body
    );
    for (at, n) in counts.iter().enumerate() {
        let stored = rest_prefixed(
            &emulator,
            domain,
            "GET",
            &format!("/bulk-default/_doc/{at}"),
            None,
        )
        .await;
        let expected = json!({ "n": n, "doubled": n * 2 });
        assert_eq!(
            stored.body["_source"], expected,
            "case \"bulk item {at}\": expected the stored source to be {expected:?}, got {:?}",
            stored.body
        );
    }
}

/// One refused declaration: the processor it carries, the status it earns, the engine's error
/// type and a fragment of the reason.
struct DeclarationRefusal {
    case: &'static str,
    processor: Value,
    status: u16,
    error_type: &'static str,
    reason: &'static str,
}

/// The table: the `script` declarations the engine refuses when the pipeline is DECLARED —
/// which is where the engine reads a pipeline's processors, so none of these is ever stored.
fn declaration_refusals() -> Vec<DeclarationRefusal> {
    vec![
        DeclarationRefusal {
            case: "a source the engine cannot compile",
            processor: json!({ "script": { "source": "this is not a script" } }),
            status: 400,
            error_type: "script_exception",
            reason: "compile error",
        },
        DeclarationRefusal {
            case: "a source with an unbalanced brace",
            processor: json!({ "script": { "source": "if (ctx.n > 1) { ctx.big = true;" } }),
            status: 400,
            error_type: "script_exception",
            reason: "compile error",
        },
        DeclarationRefusal {
            case: "a language no engine of this cluster registers",
            processor: json!({ "script": { "lang": "mustache", "source": "ctx.n = 1" } }),
            status: 400,
            error_type: "illegal_argument_exception",
            reason: "script_lang not supported [mustache]",
        },
        DeclarationRefusal {
            case: "a stored script, which this cluster holds none of",
            processor: json!({ "script": { "id": "stored-one" } }),
            status: 400,
            error_type: "illegal_argument_exception",
            reason: "unable to find script [stored-one]",
        },
        DeclarationRefusal {
            case: "a script carrying no source at all",
            processor: json!({ "script": { "lang": "painless" } }),
            status: 400,
            error_type: "parse_exception",
            reason: "[source] required property is missing",
        },
    ]
}

/// RULE: a `script` declaration the engine cannot read or compile refuses the pipeline when it
/// is DECLARED, and the cluster then holds no pipeline for that id — a pipeline that is
/// accepted is one that runs whole.
#[tokio::test]
async fn a_script_the_engine_cannot_compile_refuses_the_declaration() {
    let emulator = Emulator::new();
    let domain = "ingest-script-refused";
    given_domain(&emulator, domain).await;

    for (at, row) in declaration_refusals().into_iter().enumerate() {
        let case = row.case;
        let id = format!("refused-{at}");
        let declared = declare(&emulator, domain, &id, json!([row.processor.clone()])).await;
        assert_eq!(
            declared.status, row.status,
            "case {case:?}: expected {}, got {} with {:?}",
            row.status, declared.status, declared.body
        );
        assert_eq!(
            error_type(&declared),
            row.error_type,
            "case {case:?}: expected the error type {}, got {:?}",
            row.error_type,
            declared.body
        );
        let reason = declared.body["error"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            reason.contains(row.reason),
            "case {case:?}: expected the reason to carry {:?}, got {reason:?}",
            row.reason
        );
        let read = rest_prefixed(
            &emulator,
            domain,
            "GET",
            &format!("/_ingest/pipeline/{id}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: expected the refused pipeline not to be stored, got {} with {:?}",
            read.status, read.body
        );
    }
}

/// RULE: a script that RAISES over the document it was given refuses that document's write
/// with the engine's own `script_exception`, and nothing is stored for it — a document the
/// pipeline could not process is not stored unprocessed.
#[tokio::test]
async fn a_script_that_raises_over_a_document_refuses_that_write() {
    let emulator = Emulator::new();
    let domain = "ingest-script-raises";
    given_domain(&emulator, domain).await;

    let id = "script-raises";
    let declared = declare(
        &emulator,
        domain,
        id,
        // A source that compiles and raises only for a document that carries no `nested`
        // object: the SAME pipeline serves one document and refuses another, which is what
        // makes this the document's failure rather than the declaration's.
        json!([{ "script": { "source": "ctx.reached = ctx.nested.depth;" } }]),
    )
    .await;
    assert_eq!(
        declared.status, 200,
        "case \"a script that compiles\": expected the pipeline declared, got {} with {:?}",
        declared.status, declared.body
    );

    let served = rest_prefixed(
        &emulator,
        domain,
        "PUT",
        &format!("/raising/_doc/served?pipeline={id}"),
        Some(json!({ "nested": { "depth": 4 } })),
    )
    .await;
    assert_eq!(
        (served.status, served.body["result"].clone()),
        (201, json!("created")),
        "case \"a document the script can read\": expected the write taken, got {} with {:?}",
        served.status,
        served.body
    );
    let stored = rest_prefixed(&emulator, domain, "GET", "/raising/_doc/served", None).await;
    assert_eq!(
        stored.body["_source"],
        json!({ "nested": { "depth": 4 }, "reached": 4 }),
        "case \"a document the script can read\": expected the derived field stored, got {:?}",
        stored.body
    );

    for (case, document) in [
        ("a document carrying no nested object", json!({ "message": "hello" })),
        ("a document whose nested member is null", json!({ "nested": null })),
    ] {
        let refused = rest_prefixed(
            &emulator,
            domain,
            "PUT",
            &format!("/raising/_doc/refused?pipeline={id}"),
            Some(document),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected the write refused, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            error_type(&refused),
            "script_exception",
            "case {case:?}: expected the engine's script error type, got {:?}",
            refused.body
        );
        let absent = rest_prefixed(&emulator, domain, "GET", "/raising/_doc/refused", None).await;
        assert_eq!(
            absent.status, 404,
            "case {case:?}: expected nothing stored for the refused write, got {} with {:?}",
            absent.status, absent.body
        );
    }
}
