// SPDX-License-Identifier: CC0-1.0

//! The NAME a stack declares for an `AWS::SSM::Parameter` is the name Parameter Store answers
//! a read of that parameter by, separator and all.
//!
//! The rule under test: **a read of ONE NAMED parameter reports the parameter under the very
//! `Name` its request asked with** — `GetParameter` takes "the name or Amazon Resource Name
//! (ARN) of the parameter that you want to query"
//! (`smithy_query(query="doc", shape="GetParameterRequest", member="Name")`) and answers with
//! that parameter's `Parameter`, whose `Name` is "the name of the parameter"
//! (`smithy_query(query="doc", shape="Parameter", member="Name")`) — so a hierarchical name,
//! which "must include a leading forward slash character (/)"
//! (`smithy_query(query="doc", shape="PutParameterRequest", member="Name")`), comes back with
//! that separator rather than with a normalised or trimmed spelling of it. The name is
//! therefore round-trippable: fed straight into the next call (a history read, a tag write) it
//! reaches the parameter the read came from.
//!
//! Who created the parameter changes nothing about that: CloudFormation creates an
//! `AWS::SSM::Parameter` in Parameter Store under the name the template declared — that name is
//! the resource's physical id, which is what `Ref` on the type returns — so a client that
//! deploys a stack and reads the parameter back by the name it declared gets that same name
//! echoed, and the stack's own projections of it (the physical resource id and the outputs
//! built from it) say the same.
//!
//! Three crates have to agree for that to hold — CloudFormation holds the parent and the child
//! stack it creates, Amazon S3 holds the child template the nested-stack resource points at,
//! and AWS Systems Manager holds the parameters both stacks declare — so the suite lives here
//! rather than in any one of them.
//!
//! The rows span what the rule generalises over: how many levels the declared name has (one,
//! two, five), whether a one-level name is written with the separator or bare, which symbols
//! the name carries, the parameter's `Type` (`String` and `StringList`), its value, how many
//! versions it holds, and whether the read names a version at all. Each row is declared TWICE —
//! once by the parent stack and once by the nested child stack — so the rule is asserted over
//! both a top-level and a nested declaration.
//!
//! Nothing here sleeps for a span the emulator owes: the one wait polls for the CONDITION (the
//! deployment reaching a terminal status) with a deadline far longer than the spans this
//! emulator gives those transitions.

use std::collections::BTreeMap;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

// The CloudFormation wire, the stack wait and the request envelope the suite about a completed
// stack's outputs owns, so no two suites drift about what settling is.
use crate::cloudformation_completed_stack_output_values::{
    authorization, cloudformation, completed_stack, dispatch, Answered, ACCOUNT, REGION,
};
use crate::query_wire::{outputs_of, physical_ids_of};

/// The bucket the child template is staged in, which is where the nested stack's `TemplateURL`
/// points.
const STAGING_BUCKET: &str = "cfn-ssm-parameter-name-round-trip";

/// The logical id the parent gives its nested stack.
const CHILD_LOGICAL_ID: &str = "Child";

/// One row: the two names it declares — one in the parent stack, one in the nested child — and
/// the parameter they are declared with.
struct Row {
    case: &'static str,
    /// The stem of the logical ids the row's two resources are declared under.
    logical: &'static str,
    /// The name the CHILD stack declares, and the one the PARENT stack declares.
    in_child: &'static str,
    in_parent: &'static str,
    /// `PutParameter`'s own `Type` and `Value`, which the type passes straight through.
    parameter_type: &'static str,
    value: &'static str,
}

/// The table every assertion below walks.
///
/// The symbols the names carry are the ones the name rule admits — "Parameter names can include
/// only the following symbols and letters: a-zA-Z0-9_.-" beside the `/` separator
/// (`smithy_query(query="doc", shape="PutParameterRequest", member="Name")`).
const ROWS: &[Row] = &[
    Row {
        case: "a one-level name written with the hierarchy separator",
        logical: "Rooted",
        in_child: "/cfn-ssm-echo-rooted-child",
        in_parent: "/cfn-ssm-echo-rooted-parent",
        parameter_type: "String",
        value: "hello",
    },
    Row {
        case: "a one-level name written bare",
        logical: "Bare",
        in_child: "cfn-ssm-echo-bare-child",
        in_parent: "cfn-ssm-echo-bare-parent",
        parameter_type: "String",
        value: "bare-value",
    },
    Row {
        case: "a two-level name",
        logical: "TwoLevels",
        in_child: "/cfn-ssm-echo/two-child",
        in_parent: "/cfn-ssm-echo/two-parent",
        parameter_type: "String",
        value: "second-level",
    },
    Row {
        case: "a five-level name holding a list",
        logical: "FiveLevels",
        in_child: "/cfn-ssm-echo/a/b/c/five-child",
        in_parent: "/cfn-ssm-echo/a/b/c/five-parent",
        parameter_type: "StringList",
        value: "one,two,three",
    },
    Row {
        case: "a name of the symbols the name rule admits",
        logical: "Symbols",
        in_child: "/cfn-ssm-echo/under_score.dot-dash/0-child",
        in_parent: "/cfn-ssm-echo/under_score.dot-dash/0-parent",
        parameter_type: "String",
        value: "mixed.value-0_1",
    },
];

/// Which stack declared the parameter one assertion is about.
#[derive(Clone, Copy, Debug)]
enum Declared {
    InParent,
    InChild,
}

impl Declared {
    /// The name the row declares in this stack.
    fn name(self, row: &Row) -> &'static str {
        match self {
            Self::InParent => row.in_parent,
            Self::InChild => row.in_child,
        }
    }

    /// The logical id the row's resource carries in this stack.
    fn logical_id(self, row: &Row) -> String {
        match self {
            Self::InParent => format!("Top{}", row.logical),
            Self::InChild => format!("Child{}", row.logical),
        }
    }

    /// The parent output key carrying the name this stack declared: its own `Ref`, or the
    /// child's output read back through the nested-stack resource.
    fn output_key(self, row: &Row) -> String {
        format!("{}Name", self.logical_id(row))
    }
}

/// Every row, in both of the stacks that declare it.
fn placements() -> Vec<(&'static Row, Declared)> {
    ROWS.iter()
        .flat_map(|row| [(row, Declared::InParent), (row, Declared::InChild)])
        .collect()
}

/// The services this suite exercises, mounted on ONE engine exactly as `core/router/src/lib.rs`
/// mounts them: CloudFormation holds the parent and the child it creates, Amazon S3 holds the
/// staged child template, and AWS Systems Manager holds the parameters the stacks declare.
fn build_router() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Request authentication is off, as in the suites beside this one: what is under test is
    // what the services answer, never signature verification.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        std::sync::Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        engine,
    ));
    router
}

/// Call one Amazon S3 operation over its REST surface, path-style — the addressing the emulated
/// service routes on.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> Answered {
    dispatch(
        router,
        method,
        &format!("s3.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/octet-stream"),
            ("authorization", &authorization("s3")),
        ],
        Bytes::from(body.to_string()),
    )
    .await
}

/// Call one AWS Systems Manager operation over its `awsJson1_1` wire (service shape
/// `AmazonSSM`).
async fn ssm(router: &MultiServiceRouter, operation: &str, request: &Value) -> Answered {
    dispatch(
        router,
        "POST",
        &format!("ssm.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("AmazonSSM.{operation}")),
            ("authorization", &authorization("ssm")),
        ],
        Bytes::from(request.to_string()),
    )
    .await
}

/// Call one Systems Manager operation, asserting it was SERVED, and answer its document.
async fn served(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let answered = ssm(router, operation, request).await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected {operation} {request} to be served, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()
}

/// The CHILD template: one parameter per row, each publishing the name it was created under as
/// an output read with a `Ref`, which for this type "returns the name of the parameter".
fn child_template() -> String {
    let mut resources = Map::new();
    let mut outputs = Map::new();
    for row in ROWS {
        let logical = Declared::InChild.logical_id(row);
        resources.insert(logical.clone(), declaration(row, row.in_child));
        outputs.insert(
            Declared::InChild.output_key(row),
            json!({"Value": {"Ref": logical}}),
        );
    }
    json!({"Resources": resources, "Outputs": outputs}).to_string()
}

/// The PARENT template: the nested stack, one parameter per row of its own, and an output per
/// declared parameter — its own by `Ref`, the child's by `Fn::GetAtt <Child>.Outputs.<key>`.
fn parent_template(child_key: &str) -> String {
    let mut resources = Map::new();
    resources.insert(
        CHILD_LOGICAL_ID.to_string(),
        json!({
            "Type": "AWS::CloudFormation::Stack",
            "Properties": {"TemplateURL": staged_url(child_key)},
        }),
    );
    let mut outputs = Map::new();
    for row in ROWS {
        let logical = Declared::InParent.logical_id(row);
        resources.insert(logical.clone(), declaration(row, row.in_parent));
        outputs.insert(
            Declared::InParent.output_key(row),
            json!({"Value": {"Ref": logical}}),
        );
        let child_output = Declared::InChild.output_key(row);
        outputs.insert(
            child_output.clone(),
            json!({"Value": {"Fn::GetAtt": [CHILD_LOGICAL_ID, format!("Outputs.{child_output}")]}}),
        );
    }
    json!({"Resources": resources, "Outputs": outputs}).to_string()
}

/// One `AWS::SSM::Parameter` declaration: the name the row states in this stack, with the
/// `Type` and `Value` `PutParameter` takes under those very member names.
fn declaration(row: &Row, name: &str) -> Value {
    json!({
        "Type": "AWS::SSM::Parameter",
        "Properties": {"Name": name, "Type": row.parameter_type, "Value": row.value},
    })
}

/// The URL a staged child template is addressed by, path-style.
fn staged_url(key: &str) -> String {
    format!("https://s3.{REGION}.amazonaws.com/{STAGING_BUCKET}/{key}")
}

/// The ARN Parameter Store mints for a parameter of `name`: the hierarchy the name states after
/// the `parameter/` prefix, which the leading separator is not part of.
fn parameter_arn(name: &str) -> String {
    format!(
        "arn:aws:ssm:{REGION}:{ACCOUNT}:parameter/{}",
        name.strip_prefix('/').unwrap_or(name)
    )
}

/// The estate both tests deploy: the staged child template, the parent stack that nests it, and
/// the parent's answered `DescribeStacks` body.
///
/// `stack` names the parent, so the two tests cannot collide over one name.
async fn deploy(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let created = s3(router, "PUT", &format!("/{STAGING_BUCKET}"), "").await;
    assert!(
        (200..300).contains(&created.status),
        "case {case:?}: expected Amazon S3 to create {STAGING_BUCKET:?}, got {} with {:?}",
        created.status,
        created.text()
    );
    let key = format!("{stack}-child.json");
    let staged = s3(
        router,
        "PUT",
        &format!("/{STAGING_BUCKET}/{key}"),
        &child_template(),
    )
    .await;
    assert!(
        (200..300).contains(&staged.status),
        "case {case:?}: expected Amazon S3 to hold {key:?}, got {} with {:?}",
        staged.status,
        staged.text()
    );
    completed_stack(router, case, stack, &parent_template(&key), &[]).await
}

/// The logical-id -> physical-id map of ONE stack.
async fn physical_ids(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> BTreeMap<String, String> {
    let answered = cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    let body = answered.text();
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected DescribeStackResources({stack:?}) to answer, got {} with {body}",
        answered.status
    );
    physical_ids_of(&body)
}

/// The members this suite asserts a read's `Parameter` by, as the array a comparison reads.
fn reported(parameter: &Value) -> Value {
    json!([
        parameter["Name"],
        parameter["Type"],
        parameter["Value"],
        parameter["Version"],
        parameter["ARN"],
    ])
}

/// Every projection of a stack-declared parameter names it exactly as the template declared it:
/// the stack's physical resource id, the outputs built from it, and — the read under test —
/// Parameter Store's own answer to a read of that name.
#[tokio::test]
async fn a_stack_declared_parameter_is_read_back_under_the_name_it_was_declared_with() {
    let router = build_router();
    let stack = "cfn-ssm-echo-projections";
    let described = deploy(&router, "the deployed estate", stack).await;

    let published = outputs_of(&described);
    let parent_resources = physical_ids(&router, "the deployed estate", stack).await;
    let child_stack = parent_resources
        .get(CHILD_LOGICAL_ID)
        .cloned()
        .unwrap_or_default();
    assert!(
        child_stack.starts_with("arn:"),
        "the nested stack resource must carry its child stack's own id, got {child_stack:?} in \
         {parent_resources:?}"
    );
    let child_resources = physical_ids(&router, "the child stack", &child_stack).await;

    for (row, declared) in placements() {
        let case = format!("{} declared {declared:?}", row.case);
        let name = declared.name(row);

        // The stack's own projections: the physical resource id a client reads a declared
        // resource's identity off, and the output a `Ref` to it published.
        let resources = match declared {
            Declared::InParent => &parent_resources,
            Declared::InChild => &child_resources,
        };
        let logical = declared.logical_id(row);
        assert_eq!(
            resources.get(&logical).map(String::as_str),
            Some(name),
            "case {case:?}: expected the physical resource id of {logical:?} to be the declared \
             name {name:?}, got {resources:?}"
        );
        let key = declared.output_key(row);
        assert_eq!(
            published.get(&key).map(String::as_str),
            Some(name),
            "case {case:?}: expected the {key:?} output to carry the declared name {name:?}, got \
             {published:?}"
        );

        // ...and the read under test: asked by the declared name, Parameter Store answers that
        // name, with the type and value the declaration stated and the one version the create
        // wrote.
        let read = served(&router, &case, "GetParameter", &json!({"Name": name})).await;
        assert_eq!(
            reported(&read["Parameter"]),
            json!([name, row.parameter_type, row.value, 1, parameter_arn(name)]),
            "case {case:?}: expected GetParameter({name:?}) to echo that name beside the declared \
             type and value, got {read}"
        );
    }
}

/// The name a read echoes ADDRESSES the parameter it came from: fed straight into the follow-up
/// calls a client makes with it — a history read, a tag write, a second version — it reaches
/// that very parameter rather than a name nothing is held under, and the read of the version it
/// appended, or of the one it pinned with a selector, echoes that same name.
#[tokio::test]
async fn the_name_a_read_echoes_addresses_the_parameter_it_came_from() {
    let router = build_router();
    let stack = "cfn-ssm-echo-round-trip";
    deploy(&router, "the deployed estate", stack).await;

    for (row, declared) in placements() {
        let case = format!("{} declared {declared:?}", row.case);
        let declared_name = declared.name(row);

        // The name the client now holds is the one the read handed it, not the one it sent.
        let read = served(
            &router,
            &case,
            "GetParameter",
            &json!({"Name": declared_name}),
        )
        .await;
        let echoed = read["Parameter"]["Name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            echoed, declared_name,
            "case {case:?}: the name the read hands the client is the one it asked with, got \
             {read}"
        );

        let history = served(
            &router,
            &case,
            "GetParameterHistory",
            &json!({"Name": echoed}),
        )
        .await;
        let versions: Vec<(Option<&str>, Option<i64>)> = history["Parameters"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| (entry["Value"].as_str(), entry["Version"].as_i64()))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            versions,
            vec![(Some(row.value), Some(1))],
            "case {case:?}: expected the history of the echoed name {echoed:?} to be the one \
             version the stack created, got {history}"
        );

        // A write through the echoed name reaches the parameter the read came from, which the
        // read of that parameter's tags by the DECLARED name reports.
        let tag_value = format!("{}-tagged", row.logical);
        served(
            &router,
            &case,
            "AddTagsToResource",
            &json!({
                "ResourceType": "Parameter",
                "ResourceId": echoed,
                "Tags": [{"Key": "round-trip", "Value": tag_value}],
            }),
        )
        .await;
        let listed = served(
            &router,
            &case,
            "ListTagsForResource",
            &json!({"ResourceType": "Parameter", "ResourceId": declared_name}),
        )
        .await;
        let tags: BTreeMap<String, String> = listed["TagList"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| {
                        Some((
                            entry["Key"].as_str()?.to_string(),
                            entry["Value"].as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            tags.get("round-trip").map(String::as_str),
            Some(tag_value.as_str()),
            "case {case:?}: expected the tag written through the echoed name {echoed:?} to be \
             held by the parameter {declared_name:?}, got {listed}"
        );

        // A second version written through the echoed name lands on that same parameter, and the
        // name the read echoes is the request's whatever version it serves — including the read
        // that SELECTS one, where the echoed name is the base name and the selector is reported
        // beside it ("Specify selectors by using one of the following formats:
        // parameter_name:version parameter_name:label", `smithy_query(query="doc",
        // shape="Parameter", member="Selector")`).
        let appended = format!("{}-v2", row.value);
        let overwritten = served(
            &router,
            &case,
            "PutParameter",
            &json!({
                "Name": echoed,
                "Type": row.parameter_type,
                "Value": appended,
                "Overwrite": true,
            }),
        )
        .await;
        assert_eq!(
            overwritten["Version"].as_i64(),
            Some(2),
            "case {case:?}: expected the write through the echoed name {echoed:?} to append to \
             the parameter the stack created, got {overwritten}"
        );
        let newest = served(
            &router,
            &case,
            "GetParameter",
            &json!({"Name": declared_name}),
        )
        .await;
        assert_eq!(
            reported(&newest["Parameter"]),
            json!([
                declared_name,
                row.parameter_type,
                appended,
                2,
                parameter_arn(declared_name)
            ]),
            "case {case:?}: expected the read of {declared_name:?} to echo that name beside the \
             version just written, got {newest}"
        );
        let pinned = served(
            &router,
            &case,
            "GetParameter",
            &json!({"Name": format!("{declared_name}:1")}),
        )
        .await;
        assert_eq!(
            (
                pinned["Parameter"]["Name"].as_str(),
                pinned["Parameter"]["Selector"].as_str(),
                pinned["Parameter"]["Value"].as_str(),
                pinned["Parameter"]["Version"].as_i64(),
            ),
            (Some(declared_name), Some(":1"), Some(row.value), Some(1)),
            "case {case:?}: expected the selector read of {declared_name:?}:1 to echo the base \
             name beside the selector it served, got {pinned}"
        );
    }
}
