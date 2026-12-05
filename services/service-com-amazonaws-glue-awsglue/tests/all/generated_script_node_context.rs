// SPDX-License-Identifier: CC0-1.0

//! The TRANSFORMATION CONTEXT and the FRAME every node of a generated ETL script carries.
//!
//! RULE: each node of a generated Glue codegen script is named for what it does and its
//! position in the script, and that name is the context the node runs under: the generated
//! call passes it as the call's transformation-context argument and the node's `@args`
//! annotation states the same argument, so a job's bookmarks key off a context per node. A
//! node that reads another node's frame names that frame as the `frame` argument of its
//! call and in its `@inputs` annotation, and the node that reads the catalog reads no frame,
//! so its `@inputs` is empty.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The cases differ along what the rule generalises over: where the plan writes (a catalog
//! TABLE, which adds the frames that conform the data to its stored schema, a file
//! location, a location reached through a driver), how many destinations it has (one, two —
//! one pipeline each, numbered in one counter across the script), how many fields the
//! mapping maps, and which language the code is generated in, since each language spells
//! the same two arguments its own way.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok};

/// The database the cases store their tables in.
const DATABASE: &str = "plan_context_db";

/// The table every case reads.
const SOURCE: &str = "orders";

/// The target table the catalog-sink cases write.
const TARGET: &str = "orders_copy";

/// A second target, for the case whose plan carries one pipeline per target.
const SECOND_TARGET: &str = "orders_archive";

/// How a language spells the context argument in a generated CALL, and how it opens an
/// annotation comment. The `@args` ANNOTATION names the plan's own arguments, which do not
/// depend on the language, so both languages annotate the context under
/// [`ANNOTATED_CONTEXT`].
struct Spelling {
    /// `Language`, or `None` for a request that asks for none.
    language: Option<&'static str>,
    /// What opens a codegen annotation comment.
    comment: &'static str,
    /// The argument the node's own name is passed as by the generated call.
    context: &'static str,
    /// Whether the code is read off `ScalaCode` rather than `PythonScript`.
    scala: bool,
}

/// The argument the `@args` annotation of a node states its context under, in either
/// language: the plan's own argument name.
const ANNOTATED_CONTEXT: &str = "transformation_ctx";

/// The Python spelling, which is also what a request asking for no language is answered in.
const PYTHON: Spelling = Spelling {
    language: None,
    comment: "##",
    context: "transformation_ctx",
    scala: false,
};

/// The same, asked for by name.
const PYTHON_BY_NAME: Spelling = Spelling {
    language: Some("PYTHON"),
    comment: "##",
    context: "transformation_ctx",
    scala: false,
};

/// The Scala spelling.
const SCALA: Spelling = Spelling {
    language: Some("SCALA"),
    comment: "//",
    context: "transformationContext",
    scala: true,
};

/// One case: what the request asks for, and in which language.
struct Case {
    case: &'static str,
    spelling: &'static Spelling,
    /// The target tables the request names.
    sinks: Vec<&'static str>,
    /// The `Mapping` list the request carries.
    mapping: Vec<Value>,
    /// The `Location` the request states, for a plan with no target table.
    location: Option<Value>,
}

/// One node of a generated script, as the script writes it out.
///
/// Read the same way by every suite that asserts on generated code ([`nodes_of`]).
#[derive(Debug)]
pub(crate) struct Node {
    /// The name the node binds, from its `@return` annotation.
    pub(crate) name: String,
    /// The text of its `@args` annotation.
    pub(crate) args: String,
    /// The text of its `@inputs` annotation.
    pub(crate) inputs: String,
    /// The statement that binds its name.
    pub(crate) statement: String,
}

/// The nodes of `script`, in the order it writes them: each is the annotations that stand
/// above one statement and the statement itself.
pub(crate) fn nodes_of(script: &str, comment: &str) -> Vec<Node> {
    let args_prefix = format!("{comment} @args: ");
    let return_prefix = format!("{comment} @return: ");
    let inputs_prefix = format!("{comment} @inputs: ");
    let mut nodes: Vec<Node> = Vec::new();
    let mut args = String::new();
    let mut inputs = String::new();
    let mut name: Option<String> = None;
    for raw in script.lines() {
        let line = raw.trim();
        if let Some(stated) = line.strip_prefix(&args_prefix) {
            args = stated.to_string();
        } else if let Some(stated) = line.strip_prefix(&return_prefix) {
            name = Some(stated.to_string());
        } else if let Some(stated) = line.strip_prefix(&inputs_prefix) {
            inputs = stated.to_string();
        } else if !line.starts_with(comment) {
            if let Some(bound) = name.take() {
                nodes.push(Node {
                    name: bound,
                    args: std::mem::take(&mut args),
                    inputs: std::mem::take(&mut inputs),
                    statement: line.to_string(),
                });
            }
        }
    }
    nodes
}

/// Store the database and the tables every case reads and writes.
async fn given(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    for table in [SOURCE, TARGET, SECOND_TARGET] {
        ok(
            router,
            "CreateTable",
            &json!({
                "DatabaseName": DATABASE,
                "TableInput": {
                    "Name": table,
                    "StorageDescriptor": {
                        "Location": format!("s3://bucket/{table}/"),
                        "Columns": [
                            { "Name": "id", "Type": "int" },
                            { "Name": "name", "Type": "string" },
                        ],
                    },
                },
            }),
        )
        .await;
    }
}

/// The `GetPlan` body one case sends.
fn request(case: &Case) -> Value {
    let mut body = json!({
        "Source": { "DatabaseName": DATABASE, "TableName": SOURCE },
        "Mapping": case.mapping.clone(),
    });
    if !case.sinks.is_empty() {
        body["Sinks"] = Value::Array(
            case.sinks
                .iter()
                .map(|sink| json!({ "DatabaseName": DATABASE, "TableName": sink }))
                .collect(),
        );
    }
    if let Some(location) = &case.location {
        body["Location"] = location.clone();
    }
    if let Some(language) = case.spelling.language {
        body["Language"] = json!(language);
    }
    body
}

/// One mapping entry per field name, mapping the stored column onto itself.
fn mapping(fields: &[&str]) -> Vec<Value> {
    fields
        .iter()
        .map(|field| json!({ "SourcePath": field }))
        .collect()
}

/// The cases: one per shape of destination, count of pipelines and language.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "one catalog target, in the language a request names none of",
            spelling: &PYTHON,
            sinks: vec![TARGET],
            mapping: mapping(&["id"]),
            location: None,
        },
        Case {
            case: "two catalog targets, one pipeline each",
            spelling: &PYTHON_BY_NAME,
            sinks: vec![TARGET, SECOND_TARGET],
            mapping: mapping(&["id", "name"]),
            location: None,
        },
        Case {
            case: "a file location, which the mapped frame is written to directly",
            spelling: &PYTHON_BY_NAME,
            sinks: Vec::new(),
            mapping: mapping(&["id", "name"]),
            location: Some(json!({
                "S3": [
                    { "Name": "path", "Value": "s3://bucket/out/" },
                    { "Name": "format", "Value": "csv" },
                ],
            })),
        },
        Case {
            case: "a location reached through a driver",
            spelling: &PYTHON_BY_NAME,
            sinks: Vec::new(),
            mapping: mapping(&["id"]),
            location: Some(json!({
                "Jdbc": [{ "Name": "url", "Value": "jdbc:mysql://host:3306/sales" }],
            })),
        },
        Case {
            case: "one catalog target, in Scala",
            spelling: &SCALA,
            sinks: vec![TARGET],
            mapping: mapping(&["id"]),
            location: None,
        },
    ]
}

/// Every node of every generated script runs under the context its own name is: the
/// generated call passes it, and the node's `@args` annotation states it as the plan's own
/// argument.
#[tokio::test]
async fn every_generated_node_runs_under_the_context_of_its_own_name() {
    let router = emulator();
    given(&router).await;
    for case in cases() {
        let label = case.case;
        let answered = ok(&router, "GetPlan", &request(&case)).await;
        let member = if case.spelling.scala {
            "ScalaCode"
        } else {
            "PythonScript"
        };
        let script = answered[member].as_str().unwrap_or_else(|| {
            panic!("case {label:?}: the code must come back on {member}, got {answered}")
        });
        let nodes = nodes_of(script, case.spelling.comment);
        assert!(
            nodes.len() >= 3,
            "case {label:?}: a plan reads, maps and writes, so it has at least three nodes, \
             got {nodes:?}"
        );
        for node in &nodes {
            let annotated = format!("{ANNOTATED_CONTEXT} = \"{}\"", node.name);
            assert!(
                node.args.contains(&annotated),
                "case {label:?}: node {} must be annotated with {annotated}, got {:?}",
                node.name,
                node.args
            );
            let passed = format!("{} = \"{}\"", case.spelling.context, node.name);
            assert!(
                node.statement.contains(&passed),
                "case {label:?}: the call of node {} must pass {passed}, got {:?}",
                node.name,
                node.statement
            );
        }
    }
}

/// Every node that reads another node's frame names that frame, in its `@inputs`
/// annotation and — where the language passes it as an argument — in its call; the node
/// that reads the catalog reads no frame at all.
#[tokio::test]
async fn every_generated_node_names_the_frame_it_reads() {
    let router = emulator();
    given(&router).await;
    for case in cases() {
        let label = case.case;
        let answered = ok(&router, "GetPlan", &request(&case)).await;
        let member = if case.spelling.scala {
            "ScalaCode"
        } else {
            "PythonScript"
        };
        let script = answered[member].as_str().unwrap_or_else(|| {
            panic!("case {label:?}: the code must come back on {member}, got {answered}")
        });
        let nodes = nodes_of(script, case.spelling.comment);
        let source = &nodes[0];
        assert_eq!(
            source.inputs, "[]",
            "case {label:?}: the node that reads the catalog reads no frame, got {:?}",
            source.inputs
        );
        for node in &nodes[1..] {
            let read = node
                .inputs
                .strip_prefix("[frame = ")
                .and_then(|named| named.strip_suffix(']'))
                .unwrap_or_else(|| {
                    panic!(
                        "case {label:?}: node {} must name the frame it reads as a frame, got \
                         {:?}",
                        node.name, node.inputs
                    )
                });
            assert!(
                nodes.iter().any(|other| other.name == read),
                "case {label:?}: node {} reads {read}, which the script must bind, got \
                 {nodes:?}",
                node.name
            );
            assert!(
                node.statement.contains(read),
                "case {label:?}: the call of node {} must read {read}, got {:?}",
                node.name,
                node.statement
            );
            if !case.spelling.scala {
                assert!(
                    node.statement.contains(&format!("frame = {read}")),
                    "case {label:?}: the call of node {} must take {read} as its frame \
                     argument, got {:?}",
                    node.name,
                    node.statement
                );
            }
        }
    }
}
