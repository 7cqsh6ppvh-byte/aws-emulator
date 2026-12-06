// SPDX-License-Identifier: CC0-1.0

//! WHICH parameter block a rule's target may carry, what its path parameter values have to
//! say, and how many targets one request may name — driven over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter`, so routing, deserialization, the modelled-constraint validator, the
//! handler and serialization are all exercised.
//!
//! Four rules, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A parameter block of `Target` configures a delivery to ONE class of resource, so a
//!    target whose `Arn` names a resource of another class is refused whole, 400
//!    `ValidationException` — worded per BLOCK: one names the member in the plural
//!    (`Parameter(s) <member> not supported for target: <Id>.`), one in the singular
//!    (`Parameter <member> is not valid for target <Id>.`) and the shard-assignment
//!    parameters name themselves (`Kinesis Parameters for target <Id> is invalid.`) — and
//!    that verdict is reached once every constraint the request's own members are held to
//!    ahead of the block each belongs to has been met: a member outside a modelled bound, a
//!    map KEY outside its own grammar and a query string's values alike are answered BEFORE
//!    the block, while a HEADER parameter's value is judged after the block that carries it.
//!    What the target's ARN NAMES is settled before all of it: an ARN addressing nothing a
//!    rule could invoke is refused as the ARN it is not.
//! 2. A path parameter value that is empty, or whitespace alone, is outside
//!    `PathParameter`'s own expression, so it is refused at the member the list sat at over
//!    the element shape's declared set — and the rule the request named stays deletable,
//!    since nothing of a refused request is stored.
//! 3. One request may name at most the ten targets both target operations document, whichever
//!    rule it writes and whether it adds them or removes them.
//! 4. A query-string VALUE is held to its own expression, which excludes the control
//!    characters it names and NOT the two it does not: a value carrying a carriage return or
//!    a line feed is stored, one carrying a bell or a delete is refused.
//!
//! The rows differ along what each rule generalises over: the SERVICE and resource type the
//! target's ARN names, which of the nine blocks the entry carries, whether that block applies
//! to that class, the position of the offending target in the request, the size and shape of
//! the path parameter values, the number of entries one request names (at the limit, one past
//! it) and which character a query-string value carries. Every bound and expression the rows
//! expect is the MODEL's, written out here rather than imported, and each is cited on the
//! constant that carries it.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "eu-central-1";

/// The error code every refused input member of this service answers under.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The event pattern every rule below carries.
const PATTERN: &str = r#"{"source":["com.demo.orders"]}"#;

/// `HeaderValue`: `@length 0..512` — `smithy_query(query="shape", shape="HeaderValue")`.
const HEADER_VALUE_MAX: usize = 512;

/// `HeaderKey`: `@length 0..512`, `@pattern ^[!#$%&'*+-.^_`|~0-9a-zA-Z]+$` —
/// `smithy_query(query="shape", shape="HeaderParametersMap,HeaderKey")`. This service
/// publishes THIS expression as the model declares it, the whole-value pair included
/// (`src/state/published_pattern.rs` is that reference data; the other key shapes of the
/// same structure are published without it).
const HEADER_KEY_MAX: usize = 512;
const HEADER_KEY_MIN: usize = 0;
const HEADER_KEY_PATTERN_BODY: &str = r"^[!#$%&'*+-.^_`|~0-9a-zA-Z]+$";

/// `CapacityProviderStrategyItem$base`: `@range 0..100000` —
/// `smithy_query(query="shape", shape="CapacityProviderStrategyItem")`.
const CAPACITY_PROVIDER_BASE_MAX: usize = 100_000;

/// `QueryStringValue`'s own expression, as the model declares it
/// (`smithy_query(query="shape", shape="QueryStringValue")`): it excludes `\x00`-`\x09`,
/// `\x0B`, `\x0C`, `\x0E`-`\x1F` and `\x7F`, and so admits the carriage return (`\x0D`) and
/// the line feed (`\x0A`) it does not name.
const QUERY_VALUE_PATTERN_BODY: &str = r"[^\x00-\x09\x0B\x0C\x0E-\x1F\x7F]+";

/// `QueryStringValue`: `@length 0..512` — same query as above.
const QUERY_VALUE_MAX: usize = 512;
const QUERY_VALUE_MIN: usize = 0;

/// `PathParameter`'s own expression, as the model declares it
/// (`smithy_query(query="shape", shape="PathParameterList,PathParameter")`) — quoted as this
/// service PUBLISHES it, which for this shape is the model's text less the anchor that closes
/// it (`src/state/published_pattern.rs` holds that reference data).
const PATH_PARAMETER_PATTERN_BODY: &str = r"^(?!\s*$).+";

/// `RunCommandTargetKey`: `@length 1..128`, `@pattern ^[\p{L}\p{Z}\p{N}_.:/=+\-@]*$` —
/// `smithy_query(query="shape", shape="RunCommandTarget")`. This service publishes THIS
/// expression as the model declares it, the whole-value pair included
/// (`src/state/published_pattern.rs` holds that reference data).
const RUN_COMMAND_KEY_PATTERN_BODY: &str = r"^[\p{L}\p{Z}\p{N}_.:/=+\-@]*$";

/// The number of targets one request of either target operation may name: "the maximum number
/// of entries per request is 10" (`PutTargets` and `RemoveTargets`, each operation's own
/// documentation).
const MAX_TARGETS_PER_REQUEST: usize = 10;

fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let credential = format!(
        "AKIDTESTTESTTEST/20260101/{REGION}/events/aws4_request, SignedHeaders=host, \
         Signature=0000"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!("AWS4-HMAC-SHA256 Credential={credential}"),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        })
    };
    (status, parsed)
}

/// The wire error code of a failure body (`__type` on awsJson), without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
        .unwrap_or_default()
}

/// The `message` a failure body carries.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The account every ARN below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The role a target of a class EventBridge invokes by making an API call hands over.
fn invoke_role() -> String {
    format!("arn:aws:iam::{}:role/events-invoke", account())
}

/// The refusal a target carrying a parameter block its own resource has no use for earns,
/// for the blocks whose refusal names the `Target` member.
fn not_supported(member: &str, target_id: &str) -> String {
    format!("Parameter(s) {member} not supported for target: {target_id}.")
}

/// The refusal the block whose wording names the member in the SINGULAR earns.
fn not_valid_for_target(member: &str, target_id: &str) -> String {
    format!("Parameter {member} is not valid for target {target_id}.")
}

/// The refusal the ONE block whose wording names its parameters in prose earns.
fn invalid_parameters(parameters: &str, target_id: &str) -> String {
    format!("{parameters} for target {target_id} is invalid.")
}

/// The refusal a header parameter map holding an inadmissible KEY earns: the clause stated at
/// the map member, quoting the map the request carried and listing the key shape's whole
/// declared set.
fn header_key_refusal(key: &str, value: &str) -> String {
    format!(
        "1 validation error detected: Value '{{{key}={value}}}' at \
         'targets.1.member.httpParameters.headerParameters' failed to satisfy constraint: \
         Map keys must satisfy constraint: [Member must have length less than or equal to \
         {HEADER_KEY_MAX}, Member must have length greater than or equal to {HEADER_KEY_MIN}, \
         Member must satisfy regular expression pattern: {HEADER_KEY_PATTERN_BODY}]"
    )
}

/// A rule on the default bus carrying [`PATTERN`], asserted to be accepted.
async fn given_rule(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(
        router,
        "PutRule",
        &json!({ "Name": name, "EventPattern": PATTERN }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRule {name} answered {status} {body}"
    );
}

/// The ids of the targets `rule` carries.
async fn listed_target_ids(router: &MultiServiceRouter, case: &str, rule: &str) -> Vec<String> {
    let (status, body) = call(router, "ListTargetsByRule", &json!({ "Rule": rule })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule answered {status} {body}"
    );
    body["Targets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|target| target["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The stored target `id` of `rule`, as a read reports it (`Value::Null` when the rule
/// carries none under that id).
async fn listed_target(router: &MultiServiceRouter, case: &str, rule: &str, id: &str) -> Value {
    let (status, body) = call(router, "ListTargetsByRule", &json!({ "Rule": rule })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule answered {status} {body}"
    );
    body["Targets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|target| target["Id"].as_str() == Some(id))
        .unwrap_or(Value::Null)
}

/// One row of the parameter-block table: the target's ARN, the block it carries, and the
/// refusal the request earns (`None` for a target the service installs).
struct BlockRow {
    case: &'static str,
    /// The target's `Arn`, which is what selects the applicable block.
    arn: String,
    /// The `Target` member the block sits at, as the request spells it.
    member: &'static str,
    /// The block itself.
    block: Value,
    /// Whether the target hands EventBridge a role.
    role: bool,
    /// How many sound targets precede the one carrying the block, so the `Id` a refusal
    /// names is read off the request rather than off a constant.
    preceding: usize,
    /// The whole refusal message, or `None` when the target must be installed.
    refusal: Option<String>,
}

/// RULE 1: a parameter block applies to ONE class of resource, and a target of another class
/// carrying it is refused whole — before anything inside the block is judged.
#[tokio::test]
async fn a_parameter_block_the_target_s_resource_has_no_use_for_is_refused() {
    let router = emulator();
    let cluster = format!("arn:aws:ecs:{REGION}:{}:cluster/orders", account());
    let task_definition = format!("arn:aws:ecs:{REGION}:{}:task-definition/orders:1", account());
    let queue = format!("arn:aws:sqs:{REGION}:{}:orders", account());
    let destination = format!(
        "arn:aws:events:{REGION}:{}:api-destination/orders/11111111-2222-3333-4444-555555555555",
        account()
    );
    let gateway = format!("arn:aws:execute-api:{REGION}:{}:abc123/prod/POST/orders", account());
    let stream = format!("arn:aws:kinesis:{REGION}:{}:stream/orders", account());
    let document = format!("arn:aws:ssm:{REGION}:{}:document/AWS-RunShellScript", account());
    let job_queue = format!("arn:aws:batch:{REGION}:{}:job-queue/orders", account());
    let warehouse = format!("arn:aws:redshift:{REGION}:{}:cluster:reports", account());
    let pipeline = format!("arn:aws:sagemaker:{REGION}:{}:pipeline/orders", account());
    let graphql = format!("arn:aws:appsync:{REGION}:{}:apis/abcdefghij", account());
    let topic = format!("arn:aws:sns:{REGION}:{}:orders", account());
    let function = format!("arn:aws:lambda:{REGION}:{}:function:orders", account());

    let rows = [
        // The classes each block configures: a target of the class the block names takes it.
        BlockRow {
            case: "an ECS cluster target carrying EcsParameters",
            arn: cluster.clone(),
            member: "EcsParameters",
            block: json!({ "TaskDefinitionArn": task_definition }),
            role: true,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "an API destination target carrying HttpParameters",
            arn: destination.clone(),
            member: "HttpParameters",
            block: json!({ "HeaderParameters": { "x-trace": "v" } }),
            role: false,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "an API Gateway stage target carrying HttpParameters",
            arn: gateway,
            member: "HttpParameters",
            block: json!({ "QueryStringParameters": { "tenant": "acme" } }),
            role: true,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "a Kinesis data stream target carrying KinesisParameters",
            arn: stream.clone(),
            member: "KinesisParameters",
            block: json!({ "PartitionKeyPath": "$.detail.tenant" }),
            role: true,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "a Run Command document target carrying RunCommandParameters",
            arn: document,
            member: "RunCommandParameters",
            block: json!({
                "RunCommandTargets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
            }),
            role: false,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "a queue target carrying SqsParameters",
            arn: queue.clone(),
            member: "SqsParameters",
            block: json!({ "MessageGroupId": "orders" }),
            role: false,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "a Batch job queue target carrying BatchParameters",
            arn: job_queue,
            member: "BatchParameters",
            block: json!({ "JobDefinition": "orders", "JobName": "nightly" }),
            role: false,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "a Redshift cluster target carrying RedshiftDataParameters",
            arn: warehouse,
            member: "RedshiftDataParameters",
            block: json!({ "Database": "reports" }),
            role: false,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "a pipeline target carrying SageMakerPipelineParameters",
            arn: pipeline,
            member: "SageMakerPipelineParameters",
            block: json!({ "PipelineParameterList": [{ "Name": "day", "Value": "monday" }] }),
            role: false,
            preceding: 0,
            refusal: None,
        },
        BlockRow {
            case: "an AppSync API target carrying AppSyncParameters",
            arn: graphql,
            member: "AppSyncParameters",
            block: json!({ "GraphQLOperation": "mutation Add { add(n: 1) { id } }" }),
            role: false,
            preceding: 0,
            refusal: None,
        },
        // A target of ANOTHER class carrying the same block: refused, naming the block and
        // the entry's own `Id`.
        BlockRow {
            case: "a queue target carrying EcsParameters",
            arn: queue.clone(),
            member: "EcsParameters",
            block: json!({ "TaskDefinitionArn": task_definition }),
            role: false,
            preceding: 0,
            refusal: Some(not_supported("EcsParameters", "offending-target")),
        },
        BlockRow {
            case: "a queue target carrying HttpParameters",
            arn: queue.clone(),
            member: "HttpParameters",
            block: json!({ "QueryStringParameters": { "tenant": "acme" } }),
            role: false,
            preceding: 0,
            refusal: Some(not_supported("HttpParameters", "offending-target")),
        },
        BlockRow {
            case: "a queue target carrying RunCommandParameters",
            arn: queue.clone(),
            member: "RunCommandParameters",
            block: json!({
                "RunCommandTargets": [{ "Key": "InstanceIds", "Values": ["i-0123456789abcdef0"] }],
            }),
            role: false,
            preceding: 0,
            refusal: Some(not_valid_for_target("RunCommandParameters", "offending-target")),
        },
        BlockRow {
            case: "a queue target carrying RedshiftDataParameters",
            arn: queue.clone(),
            member: "RedshiftDataParameters",
            block: json!({ "Database": "reports" }),
            role: false,
            preceding: 0,
            refusal: Some(not_supported("RedshiftDataParameters", "offending-target")),
        },
        BlockRow {
            case: "an ECS cluster target carrying KinesisParameters beside its own block",
            arn: cluster.clone(),
            member: "KinesisParameters",
            block: json!({ "PartitionKeyPath": "$.detail.tenant" }),
            role: true,
            preceding: 0,
            refusal: Some(invalid_parameters("Kinesis Parameters", "offending-target")),
        },
        BlockRow {
            case: "a topic target carrying SqsParameters",
            arn: topic,
            member: "SqsParameters",
            block: json!({ "MessageGroupId": "orders" }),
            role: false,
            preceding: 0,
            refusal: Some(not_supported("SqsParameters", "offending-target")),
        },
        BlockRow {
            case: "a function target carrying SageMakerPipelineParameters",
            arn: function,
            member: "SageMakerPipelineParameters",
            block: json!({ "PipelineParameterList": [] }),
            role: false,
            preceding: 0,
            refusal: Some(not_supported("SageMakerPipelineParameters", "offending-target")),
        },
        BlockRow {
            case: "a data stream target carrying AppSyncParameters",
            arn: stream.clone(),
            member: "AppSyncParameters",
            block: json!({ "GraphQLOperation": "query Q { q { id } }" }),
            role: true,
            preceding: 0,
            refusal: Some(not_supported("AppSyncParameters", "offending-target")),
        },
        BlockRow {
            case: "the offending target SECOND in the request: the Id is the entry's own",
            arn: queue.clone(),
            member: "HttpParameters",
            block: json!({ "HeaderParameters": { "x-trace": "v" } }),
            role: false,
            preceding: 1,
            refusal: Some(not_supported("HttpParameters", "offending-target")),
        },
        // PRECEDENCE: what the request's own members are held to AHEAD of the block each
        // belongs to is judged first — a member outside a modelled bound, a map KEY outside
        // its own grammar and a query string's values alike — while a HEADER parameter's
        // value is judged after the block that carries it.
        BlockRow {
            case: "a queue target carrying HttpParameters with an over-long header value",
            arn: queue.clone(),
            member: "HttpParameters",
            block: json!({
                "HeaderParameters": { "x-trace": "v".repeat(HEADER_VALUE_MAX + 1) },
            }),
            role: false,
            preceding: 0,
            refusal: Some(not_supported("HttpParameters", "offending-target")),
        },
        BlockRow {
            case: "a queue target carrying HttpParameters with an over-long query-string \
                   value, which is judged before the block",
            arn: queue.clone(),
            member: "HttpParameters",
            block: json!({
                "QueryStringParameters": { "tenant": "v".repeat(QUERY_VALUE_MAX + 1) },
            }),
            role: false,
            preceding: 0,
            refusal: Some(format!(
                "1 validation error detected: Value '{{tenant={}}}' at \
                 'targets.1.member.httpParameters.queryStringParameters' failed to satisfy \
                 constraint: Map value must satisfy constraint: [Member must have length \
                 less than or equal to {QUERY_VALUE_MAX}, Member must have length greater \
                 than or equal to {QUERY_VALUE_MIN}, Member must satisfy regular expression \
                 pattern: {QUERY_VALUE_PATTERN_BODY}]",
                "v".repeat(QUERY_VALUE_MAX + 1)
            )),
        },
        BlockRow {
            case: "a queue target carrying HttpParameters with a header key outside its \
                   expression",
            arn: queue.clone(),
            member: "HttpParameters",
            block: json!({ "HeaderParameters": { "bad header": "v" } }),
            role: false,
            preceding: 0,
            refusal: Some(header_key_refusal("bad header", "v")),
        },
        BlockRow {
            case: "a header key outside its expression beside an over-long value: the key \
                   is judged first",
            arn: queue.clone(),
            member: "HttpParameters",
            block: json!({
                "HeaderParameters": { "bad header": "v".repeat(HEADER_VALUE_MAX + 1) },
            }),
            role: false,
            preceding: 0,
            refusal: Some(header_key_refusal(
                "bad header",
                &"v".repeat(HEADER_VALUE_MAX + 1),
            )),
        },
        BlockRow {
            case: "a queue target carrying EcsParameters with a capacity provider base past \
                   its range",
            arn: queue.clone(),
            member: "EcsParameters",
            block: json!({
                "TaskDefinitionArn": task_definition,
                "CapacityProviderStrategy": [{
                    "capacityProvider": "FARGATE",
                    "weight": 1,
                    "base": CAPACITY_PROVIDER_BASE_MAX + 1,
                }],
            }),
            role: false,
            preceding: 0,
            refusal: Some(format!(
                "1 validation error detected: Value '{}' at \
                 'targets.1.member.ecsParameters.capacityProviderStrategy.1.member.base' \
                 failed to satisfy constraint: Member must have value less than or equal to \
                 {CAPACITY_PROVIDER_BASE_MAX}",
                CAPACITY_PROVIDER_BASE_MAX + 1
            )),
        },
        // PRECEDENCE the other way: what the ARN NAMES is settled first, so a target whose
        // ARN addresses nothing a rule could invoke is refused as the ARN it is not —
        // the class a block would be judged against is not established at all.
        BlockRow {
            case: "an ECS service ARN, which names no cluster, carrying EcsParameters",
            arn: format!("arn:aws:ecs:{REGION}:{}:service/orders/web", account()),
            member: "EcsParameters",
            block: json!({ "TaskDefinitionArn": task_definition }),
            role: true,
            preceding: 0,
            refusal: Some(format!(
                "Parameter arn:aws:ecs:{REGION}:{}:service/orders/web is not valid. Reason: \
                 Provided Arn is not in correct format.",
                account()
            )),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let rule = format!("block-{index}");
        given_rule(&router, case, &rule).await;
        let offender = "offending-target";
        let mut targets: Vec<Value> = (0..row.preceding)
            .map(|position| {
                json!({
                    "Id": format!("sound-{position}"),
                    "Arn": format!("arn:aws:sqs:{REGION}:{}:sound-{position}", account()),
                })
            })
            .collect();
        let mut target = json!({ "Id": offender, "Arn": row.arn });
        target[row.member] = row.block.clone();
        if row.role {
            target["RoleArn"] = json!(invoke_role());
        }
        targets.push(target);

        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": targets }),
        )
        .await;

        match &row.refusal {
            Some(expected) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected the request to be refused, got {status} {body}"
                );
                assert_eq!(
                    error_code(&body),
                    VALIDATION_EXCEPTION,
                    "case {case:?}: expected {VALIDATION_EXCEPTION}, got {body}"
                );
                let actual = error_message(&body);
                assert_eq!(
                    &actual, expected,
                    "case {case:?}: expected {expected:?}, got {actual:?}"
                );
                // Refused WHOLE: not even the sound targets ahead of the offender land.
                let listed = listed_target_ids(&router, case, &rule).await;
                assert!(
                    listed.is_empty(),
                    "case {case:?}: a refused request installs no target, got {listed:?}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the target to be installed, got {status} {body}"
                );
                assert_eq!(
                    body["FailedEntryCount"],
                    json!(0),
                    "case {case:?}: PutTargets reported a failed entry: {body}"
                );
                let stored = listed_target(&router, case, &rule, offender).await;
                // Every member the request sent is the member a reader gets back; a block
                // whose shape declares a DEFAULT also reports that member, which is the
                // serializer's business and not this rule's.
                for (member, sent) in row
                    .block
                    .as_object()
                    .expect("every row's block is an object")
                {
                    assert_eq!(
                        &stored[row.member][member], sent,
                        "case {case:?}: expected the stored {member} {sent:?}, got {:?}",
                        stored[row.member][member]
                    );
                }
            }
        }
    }
}

/// RULE 1b: a member INSIDE an applicable block is held to its own shape's expression, which
/// the clause quotes as this service publishes it for that shape — the half of the
/// precedence above that is reached once the block itself is one the target can use.
#[tokio::test]
async fn a_run_command_target_key_is_held_to_the_expression_the_service_publishes() {
    let router = emulator();
    let document = format!("arn:aws:ssm:{REGION}:{}:document/AWS-RunShellScript", account());

    // (case, the criteria key, whether its own shape's expression admits it)
    let rows: [(&str, &str, bool); 5] = [
        ("the instance-id criterion", "InstanceIds", true),
        ("a tag criterion, whose colon the class admits", "tag:Stage", true),
        ("a key of letters, digits and the punctuation the class names", "a9_.:/=+-@", true),
        ("a key carrying a hash, which the class admits nowhere", "tag#Stage", false),
        ("a key carrying a bang", "tag!Stage", false),
    ];

    for (index, (case, key, admitted)) in rows.iter().enumerate() {
        let rule = format!("run-command-key-{index}");
        given_rule(&router, case, &rule).await;
        let target = json!({
            "Id": "command-target",
            "Arn": document,
            "RunCommandParameters": {
                "RunCommandTargets": [{ "Key": key, "Values": ["i-0123456789abcdef0"] }],
            },
        });
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": [target] }),
        )
        .await;

        if *admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the target to be installed, got {status} {body}"
            );
            let stored = listed_target(&router, case, &rule, "command-target").await;
            assert_eq!(
                stored["RunCommandParameters"]["RunCommandTargets"][0]["Key"],
                json!(key),
                "case {case:?}: expected the key stored as sent, got {:?}",
                stored["RunCommandParameters"]
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the request to be refused, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {body}"
            );
            let expected = format!(
                "1 validation error detected: Value '{key}' at \
                 'targets.1.member.runCommandParameters.runCommandTargets.1.member.key' \
                 failed to satisfy constraint: Member must satisfy regular expression \
                 pattern: {RUN_COMMAND_KEY_PATTERN_BODY}"
            );
            let actual = error_message(&body);
            assert_eq!(
                &actual, &expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}

/// RULE 2: a path parameter value that is empty or whitespace alone is outside
/// `PathParameter`'s expression, so it is refused at the member the list sat at — and the
/// rule it was offered to stays deletable, because nothing of a refused request is stored.
#[tokio::test]
async fn a_blank_path_parameter_value_is_refused_at_the_list_member() {
    let router = emulator();
    let destination = format!(
        "arn:aws:events:{REGION}:{}:api-destination/orders/11111111-2222-3333-4444-555555555555",
        account()
    );

    // (case, the path parameter values, whether the list is admitted)
    let rows: [(&str, Vec<&str>, bool); 9] = [
        ("one sound value", vec!["orders"], true),
        ("two sound values", vec!["orders", "2026"], true),
        ("a value carrying a space beside other text", vec!["two words"], true),
        ("a value of one non-space character", vec!["x"], true),
        ("the empty list", vec![], true),
        ("the EMPTY value", vec![""], false),
        ("a value of spaces alone", vec!["   "], false),
        ("a value of a tab alone", vec!["\t"], false),
        ("one sound value beside a blank one", vec!["orders", " "], false),
    ];

    for (index, (case, values, admitted)) in rows.iter().enumerate() {
        let rule = format!("path-{index}");
        given_rule(&router, case, &rule).await;
        let target = json!({
            "Id": "path-target",
            "Arn": destination,
            "HttpParameters": { "PathParameterValues": values },
        });
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": [target] }),
        )
        .await;

        if *admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the target to be installed, got {status} {body}"
            );
            let stored = listed_target(&router, case, &rule, "path-target").await;
            assert_eq!(
                stored["HttpParameters"]["PathParameterValues"],
                json!(values),
                "case {case:?}: expected the stored values {values:?}, got {:?}",
                stored["HttpParameters"]["PathParameterValues"]
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the request to be refused, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {body}"
            );
            let expected = format!(
                "1 validation error detected: Value '[{}]' at \
                 'targets.1.member.httpParameters.pathParameterValues' failed to satisfy \
                 constraint: Member must satisfy constraint: [Member must satisfy regular \
                 expression pattern: {PATH_PARAMETER_PATTERN_BODY}]",
                values.join(", ")
            );
            let actual = error_message(&body);
            assert_eq!(
                &actual, &expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            let listed = listed_target_ids(&router, case, &rule).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: a refused request installs no target, got {listed:?}"
            );
            // The knock-on the rule's own deletability is: a rule holding no target the
            // service would never have stored is deleted without Force.
            let (status, body) = call(&router, "DeleteRule", &json!({ "Name": rule })).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the rule to be deletable, got {status} {body}"
            );
        }
    }
}

/// RULE 3: one request may name at most ten targets, whichever rule it writes and whether it
/// adds them or removes them.
#[tokio::test]
async fn one_request_may_name_at_most_ten_targets() {
    let router = emulator();
    let expected = format!("At most {MAX_TARGETS_PER_REQUEST} targets allowed for each request.");

    // (case, how many entries the request names, whether the count is admitted)
    let counts: [(&str, usize, bool); 4] = [
        ("one entry", 1, true),
        ("entries up to the limit", MAX_TARGETS_PER_REQUEST, true),
        ("one entry past the limit", MAX_TARGETS_PER_REQUEST + 1, false),
        ("twice the limit", MAX_TARGETS_PER_REQUEST * 2, false),
    ];

    for (case, count, admitted) in counts {
        let rule = format!("count-{count}");
        given_rule(&router, case, &rule).await;
        let ids: Vec<String> = (0..count).map(|position| format!("t{position}")).collect();

        // The REMOVE half: an id the rule does not carry is not a failure, so a request
        // within the limit is answered 200 and one past it is refused.
        let (status, body) = call(
            &router,
            "RemoveTargets",
            &json!({ "Rule": rule, "Ids": ids }),
        )
        .await;
        if admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: RemoveTargets of {count} ids answered {status} {body}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: RemoveTargets of {count} ids answered {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {body}"
            );
            let actual = error_message(&body);
            assert_eq!(
                &actual, &expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }

        // The ADD half: the same limit on the same request, charged before the rule's own
        // total is looked at — which is why a request past it is refused for the count
        // rather than for the rule's quota.
        let targets: Vec<Value> = (0..count)
            .map(|position| {
                json!({
                    "Id": format!("t{position}"),
                    "Arn": format!("arn:aws:sqs:{REGION}:{}:q{position}", account()),
                })
            })
            .collect();
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": targets }),
        )
        .await;
        if admitted {
            assert_ne!(
                error_message(&body),
                expected,
                "case {case:?}: PutTargets of {count} targets must not be refused for the \
                 per-request count, got {status} {body}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: PutTargets of {count} targets answered {status} {body}"
            );
            let actual = error_message(&body);
            assert_eq!(
                &actual, &expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}

/// RULE 4: a query-string value is held to its own expression — the control characters it
/// names are refused, and the two it does not name are stored.
#[tokio::test]
async fn a_query_string_value_is_held_to_the_characters_its_expression_admits() {
    let router = emulator();
    let destination = format!(
        "arn:aws:events:{REGION}:{}:api-destination/orders/11111111-2222-3333-4444-555555555555",
        account()
    );
    let longest = "v".repeat(QUERY_VALUE_MAX);
    let over_long = "v".repeat(QUERY_VALUE_MAX + 1);

    // (case, the value, whether the expression and the bounds admit it)
    let rows: [(&str, String, bool); 9] = [
        ("plain text", "acme".to_string(), true),
        ("a carriage return between two runs", "a\rb".to_string(), true),
        ("a carriage return at the end", "ab\r".to_string(), true),
        ("a line feed, which the expression does not name either", "a\nb".to_string(), true),
        ("a value at the length maximum", longest, true),
        ("a bell, which the expression names", "a\u{7}b".to_string(), false),
        ("a unit separator, which the expression names", "a\u{1f}b".to_string(), false),
        ("a delete, which the expression names", "a\u{7f}b".to_string(), false),
        ("a value one character past the maximum", over_long, false),
    ];

    for (index, (case, value, admitted)) in rows.iter().enumerate() {
        let rule = format!("query-value-{index}");
        given_rule(&router, case, &rule).await;
        let target = json!({
            "Id": "query-target",
            "Arn": destination,
            "HttpParameters": { "QueryStringParameters": { "tenant": value } },
        });
        let (status, body) = call(
            &router,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": [target] }),
        )
        .await;

        if *admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the target to be installed, got {status} {body}"
            );
            assert_eq!(
                body["FailedEntryCount"],
                json!(0),
                "case {case:?}: expected no failed entry, got {body}"
            );
            assert_eq!(
                body["FailedEntries"],
                json!([]),
                "case {case:?}: expected an empty FailedEntries, got {body}"
            );
            let stored = listed_target(&router, case, &rule, "query-target").await;
            assert_eq!(
                stored["HttpParameters"]["QueryStringParameters"]["tenant"],
                json!(value),
                "case {case:?}: expected the value stored as sent, got {:?}",
                stored["HttpParameters"]["QueryStringParameters"]
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the request to be refused, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {body}"
            );
            // The refusal is stated at the MAP member over the value shape's whole declared
            // set, which is this service's rule for a collection's elements.
            let expected = format!(
                "1 validation error detected: Value '{{tenant={value}}}' at \
                 'targets.1.member.httpParameters.queryStringParameters' failed to satisfy \
                 constraint: Map value must satisfy constraint: [Member must have length less \
                 than or equal to {QUERY_VALUE_MAX}, Member must have length greater than or \
                 equal to {QUERY_VALUE_MIN}, Member must satisfy regular expression pattern: \
                 {QUERY_VALUE_PATTERN_BODY}]"
            );
            let actual = error_message(&body);
            assert_eq!(
                &actual, &expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            let listed = listed_target_ids(&router, case, &rule).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: a refused request installs no target, got {listed:?}"
            );
        }
    }
}
