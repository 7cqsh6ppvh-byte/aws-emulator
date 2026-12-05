// SPDX-License-Identifier: CC0-1.0

//! The SKELETON a generated Glue ETL script is written in, and the context and frames its
//! nodes carry inside it.
//!
//! RULE: one skeleton per language carries every generated script, whichever operation
//! generates it. A Python script annotates the job arguments it resolves with
//! `## @params: [JOB_NAME]` on the line directly above the `getResolvedOptions` call that
//! resolves them; a Scala script opens with the Glue ETL classes a generated script stands
//! on, each imported once and in the order a Scala source file sorts its imports, plus any
//! further class the script's own statements name. Inside that skeleton every node runs under
//! a transformation context of its own — the context its own properties name, or the name the
//! node binds, spelled as a string literal, where they name none — stated by the node's
//! `@args` annotation and passed by its call in the language's own spelling of that argument;
//! and every frame an edge names is read under a parameter, the one the edge names or `frame`
//! where it names none, both in the node's `@inputs` annotation and in its call.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The cases differ along what the rule generalises over: the language the code is asked in
//! (none, `PYTHON`, `SCALA`), how a node is addressed (a Data Catalog table, connection
//! options, a transform of frames), whether the node's own properties name a context and how
//! that context is spelled, how many frames a node reads and whether each edge names a
//! parameter for its frame, and whether the generated statements name a class only some
//! scripts import.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::generated_script_node_context::nodes_of;
use crate::wire::{emulator, ok};

/// The property a node's transformation context is carried under, which is also how a node's
/// `@args` annotation states it in either language.
const CONTEXT_ARG: &str = "transformation_ctx";

/// The classes a generated Scala script imports whatever its nodes are, in the order it
/// writes them.
///
/// Source: the Glue ETL library classes AWS's generated Scala code stands on — the Glue
/// context it reads and writes through, the call site generated Glue code reports an error
/// at, the argument parser and the job the skeleton stands on, the options document the
/// reader and writer take, the Spark context and the Java conversions the job's arguments are
/// handed over as. The model types `ScalaCode` as a plain string, so the text is not modelled
/// (`smithy_query shape=ScalaCode`).
const SCALA_IMPORTS: &[&str] = &[
    "import com.amazonaws.services.glue.GlueContext",
    "import com.amazonaws.services.glue.errors.CallSite",
    "import com.amazonaws.services.glue.util.GlueArgParser",
    "import com.amazonaws.services.glue.util.Job",
    "import com.amazonaws.services.glue.util.JsonOptions",
    "import org.apache.spark.SparkContext",
    "import scala.collection.JavaConverters._",
];

/// The class a generated script imports only where one of its own statements names it: the
/// choice a node resolving a choice is written with.
const CHOICE_OPTION_IMPORT: &str = "import com.amazonaws.services.glue.ChoiceOption";

/// The annotation a Python script states the job arguments it resolves with, and the call
/// those arguments are resolved by: the annotation stands on the line directly above it.
const PARAMS_ANNOTATION: &str = "## @params: [JOB_NAME]";
const RESOLVE_CALL: &str = "args = getResolvedOptions(sys.argv, ['JOB_NAME'])";

/// How one language spells what every generated script carries.
struct Spelling {
    /// The `Language` a request states, or `None` for a request stating none.
    language: Option<&'static str>,
    /// What opens a codegen annotation comment.
    comment: &'static str,
    /// The argument a generated CALL passes the node's context as.
    context: &'static str,
    /// Whether a statement of this language passes every frame it reads as a NAMED argument:
    /// a Python call does, while a Scala statement makes a transform a method of the first
    /// frame it reads and a Scala sink writes that frame out.
    frames_named: bool,
    /// The member of the answer the code comes back in.
    member: &'static str,
}

/// The Python spelling, which is also what a request asking for no language is answered in.
const PYTHON: Spelling = Spelling {
    language: None,
    comment: "##",
    context: CONTEXT_ARG,
    frames_named: true,
    member: "PythonScript",
};

/// The same, asked for by name.
const PYTHON_BY_NAME: Spelling = Spelling {
    language: Some("PYTHON"),
    comment: "##",
    context: CONTEXT_ARG,
    frames_named: true,
    member: "PythonScript",
};

/// The Scala spelling, which takes the context under the name the Scala Glue ETL library
/// spells it with.
const SCALA: Spelling = Spelling {
    language: Some("SCALA"),
    comment: "//",
    context: "transformationContext",
    frames_named: false,
    member: "ScalaCode",
};

/// One node of a graph a request states.
fn node(id: &str, node_type: &str, args: &[(&str, &str)]) -> Value {
    json!({
        "Id": id,
        "NodeType": node_type,
        "Args": args
            .iter()
            .map(|(name, value)| json!({ "Name": name, "Value": value }))
            .collect::<Vec<Value>>(),
    })
}

/// One edge: the node whose frame is read, the node reading it, and the parameter the edge
/// names that frame as — absent where it names none.
fn edge(source: &str, target: &str, parameter: Option<&str>) -> Value {
    match parameter {
        Some(parameter) => json!({
            "Source": source,
            "Target": target,
            "TargetParameter": parameter,
        }),
        None => json!({ "Source": source, "Target": target }),
    }
}

/// What one node of a case must carry in the generated script: the context it runs under, as
/// the `@args` annotation states it, and the frames it reads, each as `parameter = source`.
struct Expected {
    id: &'static str,
    context: &'static str,
    frames: Vec<&'static str>,
}

/// One case: a graph, the language it is asked in, and what each of its nodes must carry.
struct Case {
    case: &'static str,
    spelling: &'static Spelling,
    nodes: Vec<Value>,
    edges: Vec<Value>,
    expected: Vec<Expected>,
}

impl Case {
    /// The `CreateScript` body this case sends.
    fn request(&self) -> Value {
        let mut body = json!({ "DagNodes": self.nodes, "DagEdges": self.edges });
        if let Some(language) = self.spelling.language {
            body["Language"] = json!(language);
        }
        body
    }
}

/// A source addressed by a Data Catalog table, whose own properties name no context.
fn catalog_source(id: &str) -> Value {
    node(
        id,
        "DataSource",
        &[("database", "\"sales\""), ("table_name", "\"orders\"")],
    )
}

/// The cases: one per language, per way a node is addressed, and per way a frame is named.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a catalog source and sink joined by an edge naming no parameter, in no \
                   stated language",
            spelling: &PYTHON,
            nodes: vec![
                catalog_source("DataSource0"),
                node(
                    "DataSink0",
                    "DataSink",
                    &[("database", "\"sales\""), ("table_name", "\"orders_copy\"")],
                ),
            ],
            edges: vec![edge("DataSource0", "DataSink0", None)],
            expected: vec![
                Expected {
                    id: "DataSource0",
                    context: "\"DataSource0\"",
                    frames: vec![],
                },
                Expected {
                    id: "DataSink0",
                    context: "\"DataSink0\"",
                    // The edge names no parameter, so the frame is read under the frame
                    // parameter rather than bare.
                    frames: vec!["frame = DataSource0"],
                },
            ],
        },
        Case {
            case: "the same graph, asked for in Python by name",
            spelling: &PYTHON_BY_NAME,
            nodes: vec![
                catalog_source("DataSource0"),
                node(
                    "DataSink0",
                    "DataSink",
                    &[("database", "\"sales\""), ("table_name", "\"orders_copy\"")],
                ),
            ],
            edges: vec![edge("DataSource0", "DataSink0", None)],
            expected: vec![
                Expected {
                    id: "DataSource0",
                    context: "\"DataSource0\"",
                    frames: vec![],
                },
                Expected {
                    id: "DataSink0",
                    context: "\"DataSink0\"",
                    frames: vec!["frame = DataSource0"],
                },
            ],
        },
        Case {
            case: "the same graph, asked for in Scala",
            spelling: &SCALA,
            nodes: vec![
                catalog_source("DataSource0"),
                node(
                    "DataSink0",
                    "DataSink",
                    &[("database", "\"sales\""), ("table_name", "\"orders_copy\"")],
                ),
            ],
            edges: vec![edge("DataSource0", "DataSink0", None)],
            expected: vec![
                Expected {
                    id: "DataSource0",
                    context: "\"DataSource0\"",
                    frames: vec![],
                },
                Expected {
                    id: "DataSink0",
                    context: "\"DataSink0\"",
                    frames: vec!["frame = DataSource0"],
                },
            ],
        },
        Case {
            case: "a node whose own properties name the context it runs under",
            spelling: &PYTHON_BY_NAME,
            nodes: vec![node(
                "kept",
                "SelectFields",
                &[
                    ("paths", "[\"id\"]"),
                    // A context the graph carries keeps the quoting the request sent it
                    // with: it is the graph's own property, not one the script synthesizes.
                    (CONTEXT_ARG, "'stated_ctx'"),
                ],
            )],
            edges: vec![],
            expected: vec![Expected {
                id: "kept",
                context: "'stated_ctx'",
                frames: vec![],
            }],
        },
        Case {
            case: "a connection-addressed source and a transform reading two frames, one \
                   named by its edge and one not",
            spelling: &PYTHON_BY_NAME,
            nodes: vec![
                node(
                    "left",
                    "DataSource",
                    &[
                        ("connection_type", "\"s3\""),
                        ("connection_options", "{\"paths\": [\"s3://in/left\"]}"),
                    ],
                ),
                catalog_source("right"),
                node("joined", "Join", &[("keys1", "[\"id\"]")]),
            ],
            edges: vec![
                edge("left", "joined", Some("frame1")),
                edge("right", "joined", None),
            ],
            expected: vec![
                Expected {
                    id: "left",
                    context: "\"left\"",
                    frames: vec![],
                },
                Expected {
                    id: "right",
                    context: "\"right\"",
                    frames: vec![],
                },
                Expected {
                    id: "joined",
                    context: "\"joined\"",
                    frames: vec!["frame1 = left", "frame = right"],
                },
            ],
        },
        Case {
            case: "a transform reading no frame at all, in Scala",
            spelling: &SCALA,
            nodes: vec![node("sampled", "Spigot", &[("num_records", "10")])],
            edges: vec![],
            expected: vec![Expected {
                id: "sampled",
                context: "\"sampled\"",
                frames: vec![],
            }],
        },
    ]
}

/// The code one answer carries.
fn code(case: &str, spelling: &Spelling, answered: &Value) -> String {
    answered
        .get(spelling.member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the code must come back on {member}, got {answered}",
                member = spelling.member,
            )
        })
        .to_string()
}

/// Every node of a generated script states the context it runs under and passes it, and names
/// every frame it reads under a parameter — in its annotation and in its call alike.
#[tokio::test]
async fn every_generated_node_states_its_context_and_names_every_frame_it_reads() {
    let router = emulator();
    for case in cases() {
        let label = case.case;
        let answered = ok(&router, "CreateScript", &case.request()).await;
        let script = code(label, case.spelling, &answered);
        let written = nodes_of(&script, case.spelling.comment);
        let bound: Vec<&str> = written.iter().map(|node| node.name.as_str()).collect();
        let stated: Vec<&str> = case.expected.iter().map(|node| node.id).collect();
        assert_eq!(
            bound, stated,
            "case {label:?}: expected the script to bind {stated:?}, got {bound:?} in \
             {script:?}"
        );

        for (expected, node) in case.expected.iter().zip(written.iter()) {
            let annotated = format!("{CONTEXT_ARG} = {context}", context = expected.context);
            assert!(
                node.args.ends_with(&format!("{annotated}]")),
                "case {label:?}: node {id} must be annotated with {annotated} after its own \
                 properties, got {args:?}",
                id = expected.id,
                args = node.args,
            );
            let passed = format!(
                "{parameter} = {context}",
                parameter = case.spelling.context,
                context = expected.context,
            );
            assert!(
                node.statement.contains(&passed),
                "case {label:?}: the call of node {id} must pass {passed}, got {statement:?}",
                id = expected.id,
                statement = node.statement,
            );

            let read: Vec<String> = node
                .inputs
                .trim_start_matches('[')
                .trim_end_matches(']')
                .split(", ")
                .filter(|entry| !entry.is_empty())
                .map(str::to_string)
                .collect();
            let frames: Vec<String> = expected.frames.iter().map(|frame| frame.to_string()).collect();
            assert_eq!(
                read, frames,
                "case {label:?}: node {id} must be annotated with the frames {frames:?}, got \
                 {read:?}",
                id = expected.id,
            );
            for frame in &expected.frames {
                // A Python call passes every frame it reads under its parameter; a Scala
                // statement reads its first frame as the receiver it is a method of, so what
                // its statement must name there is the frame itself.
                let named = frame
                    .split_once(" = ")
                    .map(|(_, source)| source)
                    .unwrap_or(frame);
                let must_read = if case.spelling.frames_named {
                    *frame
                } else {
                    named
                };
                assert!(
                    node.statement.contains(must_read),
                    "case {label:?}: the call of node {id} must read {must_read}, got \
                     {statement:?}",
                    id = expected.id,
                    statement = node.statement,
                );
            }
        }
    }
}

/// A generated Python script annotates the job arguments it resolves on the line directly
/// above the call that resolves them — in the script a graph is transformed into and in the
/// script a plan is generated as, which are written in the one skeleton.
#[tokio::test]
async fn the_python_skeleton_annotates_the_job_arguments_it_resolves() {
    let router = emulator();
    given_a_catalog(&router).await;
    for (case, script) in [
        (
            "a script generated from a graph",
            ok(
                &router,
                "CreateScript",
                &json!({ "DagNodes": [catalog_source("DataSource0")] }),
            )
            .await["PythonScript"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        ),
        (
            "a script generated from a plan",
            ok(&router, "GetPlan", &plan_request()).await["PythonScript"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        ),
    ] {
        let lines: Vec<&str> = script.lines().collect();
        let at = lines
            .iter()
            .position(|line| *line == RESOLVE_CALL)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the script must resolve {RESOLVE_CALL:?}, got {script:?}")
            });
        assert!(
            at > 0 && lines[at - 1] == PARAMS_ANNOTATION,
            "case {case:?}: {PARAMS_ANNOTATION:?} must stand on the line above \
             {RESOLVE_CALL:?}, got {before:?}",
            before = lines.get(at.saturating_sub(1)),
        );
    }
}

/// A generated Scala script opens with the classes every generated script imports, each once
/// and in the order a Scala source file sorts them, and imports a class only some scripts
/// name only where one of its own statements names it.
#[tokio::test]
async fn the_scala_skeleton_imports_the_classes_the_script_names() {
    let router = emulator();
    given_a_catalog(&router).await;

    // A graph of a source and a sink names no class beyond the ones every script imports.
    let generated = ok(
        &router,
        "CreateScript",
        &json!({
            "DagNodes": [catalog_source("DataSource0")],
            "Language": "SCALA",
        }),
    )
    .await;
    let script = code("a script generated from a graph", &SCALA, &generated);
    assert_eq!(
        imports_of(&script),
        SCALA_IMPORTS,
        "a generated Scala script must open with {SCALA_IMPORTS:?}, got {imports:?} in \
         {script:?}",
        imports = imports_of(&script),
    );

    // A plan writing to a catalog table resolves a choice, and the statement that resolves it
    // constructs the choice: that script, and only that script, imports the class.
    let mut request = plan_request();
    request["Language"] = json!("SCALA");
    let planned = ok(&router, "GetPlan", &request).await;
    let plan_script = code("a script generated from a plan", &SCALA, &planned);
    let mut expected: Vec<&str> = SCALA_IMPORTS.to_vec();
    expected.insert(0, CHOICE_OPTION_IMPORT);
    assert!(
        plan_script.contains("ChoiceOption("),
        "a plan writing to a catalog table must resolve a choice, got {plan_script:?}"
    );
    assert_eq!(
        imports_of(&plan_script),
        expected,
        "a generated Scala script naming a choice must import it too: expected \
         {expected:?}, got {imports:?} in {plan_script:?}",
        imports = imports_of(&plan_script),
    );
}

/// The import lines a generated Scala script opens with, in the order it writes them.
fn imports_of(script: &str) -> Vec<&str> {
    script
        .lines()
        .take_while(|line| line.starts_with("import "))
        .collect()
}

/// The `GetPlan` body the skeleton cases plan: one source table mapped onto one target table,
/// which is the plan that resolves a choice.
fn plan_request() -> Value {
    json!({
        "Source": { "DatabaseName": "skeleton_db", "TableName": "orders" },
        "Sinks": [{ "DatabaseName": "skeleton_db", "TableName": "orders_copy" }],
        "Mapping": [{ "SourcePath": "id" }],
    })
}

/// Store the database and tables the planned cases read and write.
async fn given_a_catalog(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": "skeleton_db" } }),
    )
    .await;
    for table in ["orders", "orders_copy"] {
        ok(
            router,
            "CreateTable",
            &json!({
                "DatabaseName": "skeleton_db",
                "TableInput": {
                    "Name": table,
                    "StorageDescriptor": { "Columns": [{ "Name": "id", "Type": "int" }] },
                },
            }),
        )
        .await;
    }
}
