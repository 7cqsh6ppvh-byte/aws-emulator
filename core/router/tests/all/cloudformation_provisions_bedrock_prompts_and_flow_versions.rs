// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::Bedrock::Prompt`, an
//! `AWS::Bedrock::PromptVersion`, an `AWS::Bedrock::FlowVersion` or an `AWS::Bedrock::FlowAlias`
//! deploys: each resource is created in the Amazon Bedrock Agent build-time plane that owns it
//! and published under the identity that service assigned, and a declaration that service
//! refuses rolls the deployment back with its own refusal as the resource's failure reason.
//!
//! The rule under test: **a resource type Amazon Web Services publishes is one a template may
//! declare, and a declaration of it is deployed by calling the service that OWNS the type, so
//! every handle the stack publishes resolves in that service and carries the identity that
//! service assigned.** For this family that means four things, each asserted below: the template
//! is admitted rather than refused `Template format error: Unrecognized resource types`; the
//! prompt, the cut prompt version, the cut flow version and the flow alias are all readable
//! through that service's own reads by what the stack published; what the declaration described
//! reaches that service re-cased into its own member names, with a variant's free-form
//! model-specific document carried through as the template wrote it; and a declaration that
//! service refuses — a prompt whose `DefaultVariant` names none of its `Variants` — fails its
//! resource and rolls the stack back, quoting that service's own sentence with the diagnostic its
//! SDK words for the refused call.
//!
//! Two crates have to agree for that to hold (CloudFormation submits the template and makes the
//! calls, the Bedrock Agent build-time plane serves them, and IAM serves the execution role a
//! declared flow runs as), so the suite lives here: a crate-local test can only ever see one side
//! of it.
//!
//! The rows differ along what the rule generalises over: which of the types a body declares,
//! whether the declaration NAMES the resource or leaves the name to CloudFormation, whether it
//! carries a description, variants, an inference configuration, a model-specific document or the
//! type's own `Tags`, and the template spelling (JSON with long-form intrinsics, YAML with the
//! short-form tags).
//!
//! Nothing here waits a fixed time for a stack: a deployment's transitions are clock-owed, so
//! every wait polls the condition it is waiting for until it holds or a generous deadline passes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{elements, form_encode, members_of, opt_element, outputs_of};

/// The Region every request here is signed for, and so the Region every resource belongs to.
const REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// The signing name the whole Bedrock family shares; the route decides which member serves a
/// request.
const BEDROCK: &str = "bedrock";

/// The resource types under test, spelled as the "AWS resource and property types reference"
/// spells them.
const PROMPT: &str = "AWS::Bedrock::Prompt";
const PROMPT_VERSION: &str = "AWS::Bedrock::PromptVersion";
const FLOW: &str = "AWS::Bedrock::Flow";
const FLOW_VERSION: &str = "AWS::Bedrock::FlowVersion";
const FLOW_ALIAS: &str = "AWS::Bedrock::FlowAlias";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which no row here may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The `StackStatus` values the rule is stated in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The `ResourceStatus` a refused resource reaches.
const RESOURCE_CREATE_FAILED: &str = "CREATE_FAILED";

/// An execution role ARN a declared flow may state literally, inside
/// `FlowExecutionRoleArn`'s own pattern
/// (`^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/(service-role/)?.+$`).
const LITERAL_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/cfn-authoring";

/// The model a declared prompt variant runs on, inside `PromptModelIdentifier`'s own pattern.
const MODEL_ID: &str = "anthropic.claude-3-haiku-20240307-v1:0";

/// The MODEL-SPECIFIC inference parameter a variant's `AdditionalModelRequestFields` carries.
/// Its key is the CALLER's own data — that property targets a `Document` — so the owning service
/// must report it back spelled exactly as the template wrote it, lower-case underscore included.
const MODEL_FIELD_KEY: &str = "top_k";

/// The separator CloudFormation joins the parts of a COMPOSITE primary identifier with, which is
/// what a `Ref` to such a resource returns.
const COMPOSITE: char = '|';

/// How long a wait for a deployment to settle, or for its event to be recorded, is given.
/// Generous on purpose: what is waited FOR is a condition the clock makes true.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one operation of the Bedrock Agent build-time plane over its restJson1 wire.
async fn bedrock(router: &MultiServiceRouter, method: &str, path: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("{BEDROCK}.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(BEDROCK))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One identifier as a single URI path segment: an ARN carries `:` and `/`, which would otherwise
/// split the segment the `@httpLabel` is bound to.
fn label(identifier: &str) -> String {
    identifier.replace('%', "%25").replace('/', "%2F")
}

/// `GetPrompt` on one `promptIdentifier` (`GET /prompts/{promptIdentifier}/`), optionally for one
/// numbered version (`?promptVersion=<n>`).
async fn get_prompt(
    router: &MultiServiceRouter,
    identifier: &str,
    version: Option<&str>,
) -> (u16, Value) {
    let path = match version {
        Some(version) => format!("/prompts/{}/?promptVersion={version}", label(identifier)),
        None => format!("/prompts/{}/", label(identifier)),
    };
    bedrock(router, "GET", &path).await
}

/// `GetFlowVersion` on one flow and number (`GET /flows/{flowIdentifier}/versions/{flowVersion}/`).
async fn get_flow_version(
    router: &MultiServiceRouter,
    flow: &str,
    version: &str,
) -> (u16, Value) {
    bedrock(
        router,
        "GET",
        &format!("/flows/{}/versions/{version}/", label(flow)),
    )
    .await
}

/// `GetFlowAlias` on one flow and alias (`GET /flows/{flowIdentifier}/aliases/{aliasIdentifier}`).
async fn get_flow_alias(router: &MultiServiceRouter, flow: &str, alias: &str) -> (u16, Value) {
    bedrock(
        router,
        "GET",
        &format!("/flows/{}/aliases/{}", label(flow), label(alias)),
    )
    .await
}

/// Poll `stack` until its status is no longer an `*_IN_PROGRESS` one, and answer the status it
/// settled in with the body that reported it.
async fn settled_status(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        let reached = if status == 200 {
            opt_element(&body, "StackStatus").unwrap_or_default()
        } else {
            // A stack `DescribeStacks` no longer resolves by name is GONE, which a delete
            // leaves it: that is a settled outcome too.
            String::new()
        };
        if !reached.ends_with("_IN_PROGRESS") {
            return (reached, body);
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: {stack} was still {reached:?} after {SETTLE_DEADLINE:?}: {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create the stack and answer the settled `DescribeStacks` body, asserting the template was
/// ADMITTED and the deployment reached `expected`.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
    capabilities: &[&str],
    expected: &str,
) -> String {
    let mut members = vec![("StackName", stack), ("TemplateBody", template)];
    let declared: Vec<(String, String)> = capabilities
        .iter()
        .enumerate()
        .map(|(index, capability)| {
            (
                format!("Capabilities.member.{}", index + 1),
                (*capability).to_string(),
            )
        })
        .collect();
    for (key, value) in &declared {
        members.push((key.as_str(), value.as_str()));
    }
    let (status, body) = cloudformation(router, "CreateStack", &members).await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected every declared type to be one a template may declare, got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let (reached, body) = settled_status(router, case, stack).await;
    assert_eq!(
        reached, expected,
        "case {case:?}: expected the deployment to reach {expected}, got {reached:?} with {body}"
    );
    body
}

/// One output of the settled stack, by key.
fn output(outputs: &BTreeMap<String, String>, case: &str, key: &str, body: &str) -> String {
    outputs
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {body}"))
        .clone()
}

/// Whether `id` has the form the owning service mints its ten-character identifiers in
/// (`PromptId`, `FlowId` and `FlowAliasId` are each `^[0-9a-zA-Z]{10}$` past the one reserved
/// alias id).
fn is_a_minted_id(id: &str) -> bool {
    id.len() == 10 && id.chars().all(|character| character.is_ascii_alphanumeric())
}

/// Whether `version` has the form a NUMBERED version carries (`NumericalVersion`: `^[0-9]{1,5}$`).
fn is_a_numbered_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 5
        && version.chars().all(|digit| digit.is_ascii_digit())
}

/// One prompt VARIANT in the TEMPLATE's spelling — every property is the API member of the same
/// name with an upper-cased initial. `TemplateType` and the two configuration union keys are the
/// build-time model's own `PromptTemplateType` / `PromptTemplateConfiguration` /
/// `PromptInferenceConfiguration` values; `AdditionalModelRequestFields` carries a document whose
/// key is the caller's own.
fn declared_variant(name: &str) -> Value {
    json!({
        "Name": name,
        "TemplateType": "TEXT",
        "TemplateConfiguration": {
            "Text": {
                "Text": "Summarise {{input}}.",
                "InputVariables": [{ "Name": "input" }],
            },
        },
        "ModelId": MODEL_ID,
        "InferenceConfiguration": { "Text": { "MaxTokens": 256, "Temperature": 0.2 } },
        "AdditionalModelRequestFields": { MODEL_FIELD_KEY: 50 },
    })
}

/// A passthrough flow definition in the TEMPLATE's spelling, with one output node fed from the
/// one input node. The node types, the configuration union keys and the IO data types are the
/// build-time model's own `FlowNodeType` / `FlowNodeConfiguration` / `FlowNodeIODataType` values.
fn declared_definition() -> Value {
    json!({
        "Nodes": [
            {
                "Name": "FlowInput",
                "Type": "Input",
                "Configuration": { "Input": {} },
                "Outputs": [{ "Name": "document", "Type": "String" }],
            },
            {
                "Name": "FlowOutput0",
                "Type": "Output",
                "Configuration": { "Output": {} },
                "Inputs": [{ "Name": "document", "Type": "String", "Expression": "$.data" }],
            },
        ],
        "Connections": [
            {
                "Name": "InputToOutput0",
                "Type": "Data",
                "Source": "FlowInput",
                "Target": "FlowOutput0",
                "Configuration": {
                    "Data": { "SourceOutput": "document", "TargetInput": "document" },
                },
            },
        ],
    })
}

/// What one row expects of the prompt — and of the version cut from it — its stack declares.
struct PromptRow {
    case: &'static str,
    stack: &'static str,
    template: String,
    /// The name the declaration states, or `None` where it leaves the name to CloudFormation.
    declared_name: Option<&'static str>,
    /// The `DefaultVariant` the declaration states, where it states one.
    declared_default_variant: Option<&'static str>,
    /// Whether the body also cuts a VERSION of the prompt.
    cuts_a_version: bool,
}

fn prompt_rows() -> Vec<PromptRow> {
    vec![
        // A named prompt with one variant it defaults to, and a VERSION cut from it, in JSON with
        // long-form intrinsics: every handle either resource publishes is read back.
        PromptRow {
            case: "a named prompt with a variant and a cut version, JSON spelling",
            stack: "bedrock-prompt-versioned-stack",
            template: json!({
                "Resources": {
                    "Prompt": {
                        "Type": PROMPT,
                        "Properties": {
                            "Name": "cfn-prompt-versioned",
                            "Description": "The prompt this stack deploys.",
                            "DefaultVariant": "primary",
                            "Variants": [declared_variant("primary")],
                            "Tags": { "team": "platform" },
                        },
                    },
                    "Version": {
                        "Type": PROMPT_VERSION,
                        "Properties": {
                            "PromptArn": { "Fn::GetAtt": ["Prompt", "Arn"] },
                            "Description": "The first cut.",
                            "Tags": { "team": "platform" },
                        },
                    },
                },
                "Outputs": {
                    "PromptRef": { "Value": { "Ref": "Prompt" } },
                    "PromptId": { "Value": { "Fn::GetAtt": ["Prompt", "Id"] } },
                    "PromptVersion": { "Value": { "Fn::GetAtt": ["Prompt", "Version"] } },
                    "VersionRef": { "Value": { "Ref": "Version" } },
                    "VersionNumber": { "Value": { "Fn::GetAtt": ["Version", "Version"] } },
                },
            })
            .to_string(),
            declared_name: Some("cfn-prompt-versioned"),
            declared_default_variant: Some("primary"),
            cuts_a_version: true,
        },
        // The YAML spelling, the prompt's name left to CloudFormation, no variants at all
        // (`variants` is an optional member of `CreatePrompt`) and no version cut from it.
        PromptRow {
            case: "an unnamed prompt with no variants, YAML spelling",
            stack: "bedrock-prompt-generated-stack",
            template: format!(
                "\
Resources:
  Prompt:
    Type: {PROMPT}
    Properties:
      Description: The prompt whose name CloudFormation decides.
Outputs:
  PromptRef:
    Value: !Ref Prompt
  PromptId:
    Value: !GetAtt Prompt.Id
  PromptVersion:
    Value: !GetAtt Prompt.Version
"
            ),
            declared_name: None,
            declared_default_variant: None,
            cuts_a_version: false,
        },
    ]
}

#[tokio::test]
async fn a_deployed_stack_publishes_prompts_and_cut_versions_the_owning_service_holds() {
    for row in prompt_rows() {
        let router = build_router();
        let case = row.case;
        let body = deployed(
            &router,
            case,
            row.stack,
            &row.template,
            &[],
            CREATE_COMPLETE,
        )
        .await;
        let outputs = outputs_of(&body);

        // "Ref returns the prompt ARN": the identity the owning service minted, which every call
        // on a prompt is addressed by.
        let published = output(&outputs, case, "PromptRef", &body);
        let id = output(&outputs, case, "PromptId", &body);
        assert!(
            is_a_minted_id(&id),
            "case {case:?}: expected the published Id to have the minted ^[0-9a-zA-Z]{{10}}$ \
             form, got {id:?}"
        );
        assert_eq!(
            published,
            format!("arn:aws:bedrock:{REGION}:{ACCOUNT}:prompt/{id}"),
            "case {case:?}: expected Ref to publish the ARN around the minted id, got \
             {published:?}"
        );
        // "When you create a prompt, the version created is the DRAFT version."
        assert_eq!(
            output(&outputs, case, "PromptVersion", &body),
            "DRAFT",
            "case {case:?}: expected the working version a created prompt carries, got {body}"
        );

        // The handle the stack published is one the OWNING service resolves, and the prompt it
        // resolves to is the one the template declared.
        let (status, reported) = get_prompt(&router, &published, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the build-time plane to resolve the published ARN \
             {published:?}, got {status} with {reported}"
        );
        assert_eq!(
            reported["id"].as_str(),
            Some(id.as_str()),
            "case {case:?}: expected the prompt to report the published id, got {reported}"
        );
        match row.declared_name {
            Some(name) => assert_eq!(
                reported["name"].as_str(),
                Some(name),
                "case {case:?}: expected the prompt to carry the declared name, got {reported}"
            ),
            None => {
                let generated = reported["name"].as_str().unwrap_or_default();
                assert!(
                    generated.starts_with(row.stack),
                    "case {case:?}: expected a name CloudFormation generated for the stack, got \
                     {generated:?}"
                );
            }
        }
        assert_eq!(
            reported["defaultVariant"].as_str(),
            row.declared_default_variant,
            "case {case:?}: expected the declared default variant, got {reported}"
        );

        // The VARIANT reached the owning service re-cased into its own member names all the way
        // down — and the model-specific document inside it kept the key the template wrote,
        // which is the caller's own data rather than a modelled member name.
        if row.declared_default_variant.is_some() {
            let variant = &reported["variants"][0];
            assert_eq!(
                (
                    variant["name"].as_str(),
                    variant["templateType"].as_str(),
                    variant["modelId"].as_str(),
                    variant["templateConfiguration"]["text"]["text"].as_str(),
                    variant["inferenceConfiguration"]["text"]["maxTokens"].as_i64(),
                ),
                (
                    Some("primary"),
                    Some("TEXT"),
                    Some(MODEL_ID),
                    Some("Summarise {{input}}."),
                    Some(256),
                ),
                "case {case:?}: expected the declared variant in the service's own member \
                 names, got {variant}"
            );
            assert_eq!(
                variant["additionalModelRequestFields"][MODEL_FIELD_KEY].as_i64(),
                Some(50),
                "case {case:?}: expected the model-specific key {MODEL_FIELD_KEY:?} carried \
                 through as written, got {variant}"
            );
        }

        if !row.cuts_a_version {
            continue;
        }

        // The cut VERSION publishes its own qualified ARN — the prompt's with the number the
        // owning service allocated after it — and that service resolves it as the frozen
        // snapshot the cut took.
        let version_ref = output(&outputs, case, "VersionRef", &body);
        let number = output(&outputs, case, "VersionNumber", &body);
        assert!(
            is_a_numbered_version(&number),
            "case {case:?}: expected the cut to publish a numbered version, got {number:?}"
        );
        assert_eq!(
            version_ref,
            format!("{published}:{number}"),
            "case {case:?}: expected Ref to publish the prompt's ARN qualified with the number, \
             got {version_ref:?}"
        );
        let (status, cut) = get_prompt(&router, &published, Some(&number)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the build-time plane to resolve version {number}, got \
             {status} with {cut}"
        );
        assert_eq!(
            (
                cut["version"].as_str(),
                cut["arn"].as_str(),
                cut["description"].as_str(),
                cut["defaultVariant"].as_str(),
            ),
            (
                Some(number.as_str()),
                Some(version_ref.as_str()),
                Some("The first cut."),
                row.declared_default_variant,
            ),
            "case {case:?}: expected the cut to report the snapshot it froze, got {cut}"
        );
    }
}

/// The template a flow, a VERSION of it and an ALIAS on that version are declared in, with every
/// handle the three publish read back through the stack's outputs.
fn flow_estate_template() -> String {
    json!({
        "Resources": {
            "Flow": {
                "Type": FLOW,
                "Properties": {
                    "Name": "cfn-flow-aliased",
                    "ExecutionRoleArn": LITERAL_ROLE,
                    "Definition": declared_definition(),
                },
            },
            "Version": {
                "Type": FLOW_VERSION,
                "Properties": {
                    "FlowArn": { "Fn::GetAtt": ["Flow", "Arn"] },
                    "Description": "The first cut.",
                },
            },
            "Alias": {
                "Type": FLOW_ALIAS,
                "Properties": {
                    "FlowArn": { "Fn::GetAtt": ["Flow", "Arn"] },
                    "Name": "live",
                    "Description": "The alias clients invoke.",
                    "RoutingConfiguration": [
                        { "FlowVersion": { "Fn::GetAtt": ["Version", "Version"] } },
                    ],
                    "ConcurrencyConfiguration": { "Type": "Automatic", "MaxConcurrency": 4 },
                    "Tags": { "team": "platform" },
                },
            },
        },
        "Outputs": {
            "FlowArn": { "Value": { "Fn::GetAtt": ["Flow", "Arn"] } },
            "VersionRef": { "Value": { "Ref": "Version" } },
            "VersionNumber": { "Value": { "Fn::GetAtt": ["Version", "Version"] } },
            "VersionFlowId": { "Value": { "Fn::GetAtt": ["Version", "FlowId"] } },
            "AliasRef": { "Value": { "Ref": "Alias" } },
            "AliasArn": { "Value": { "Fn::GetAtt": ["Alias", "Arn"] } },
            "AliasId": { "Value": { "Fn::GetAtt": ["Alias", "Id"] } },
            "AliasFlowId": { "Value": { "Fn::GetAtt": ["Alias", "FlowId"] } },
        },
    })
    .to_string()
}

#[tokio::test]
async fn a_deployed_stack_publishes_a_flow_version_and_alias_the_owning_service_holds() {
    let router = build_router();
    let case = "a flow, a version of it and an alias on that version";
    let stack = "bedrock-flow-estate-stack";
    let body = deployed(
        &router,
        case,
        stack,
        &flow_estate_template(),
        &[],
        CREATE_COMPLETE,
    )
    .await;
    let outputs = outputs_of(&body);
    let flow_arn = output(&outputs, case, "FlowArn", &body);

    // A flow VERSION carries no ARN of its own, so its `Ref` is the PAIR every later call on it
    // binds: the flow it was cut from and the number that service allocated.
    let number = output(&outputs, case, "VersionNumber", &body);
    assert!(
        is_a_numbered_version(&number),
        "case {case:?}: expected the cut to publish a numbered version, got {number:?}"
    );
    assert_eq!(
        output(&outputs, case, "VersionRef", &body),
        format!("{flow_arn}{COMPOSITE}{number}"),
        "case {case:?}: expected Ref to publish the flow and the number it joins, got {body}"
    );
    let flow_id = output(&outputs, case, "VersionFlowId", &body);
    assert_eq!(
        flow_arn,
        format!("arn:aws:bedrock:{REGION}:{ACCOUNT}:flow/{flow_id}"),
        "case {case:?}: expected the version to publish the flow's own id, got {body}"
    );

    let (status, cut) = get_flow_version(&router, &flow_arn, &number).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the build-time plane to resolve version {number}, got {status} \
         with {cut}"
    );
    assert_eq!(
        (
            cut["version"].as_str(),
            cut["id"].as_str(),
            cut["name"].as_str(),
            cut["executionRoleArn"].as_str(),
        ),
        (
            Some(number.as_str()),
            Some(flow_id.as_str()),
            Some("cfn-flow-aliased"),
            Some(LITERAL_ROLE),
        ),
        "case {case:?}: expected the cut to report the flow it froze, got {cut}"
    );

    // The ALIAS is addressed by its own ARN together with the flow it is on, which is the pair
    // its `Ref` publishes; the ARN nests the id that service minted under the flow.
    let alias_id = output(&outputs, case, "AliasId", &body);
    let alias_arn = output(&outputs, case, "AliasArn", &body);
    assert!(
        is_a_minted_id(&alias_id),
        "case {case:?}: expected the published alias Id to have the minted \
         ^[0-9a-zA-Z]{{10}}$ form, got {alias_id:?}"
    );
    assert_eq!(
        alias_arn,
        format!("{flow_arn}/alias/{alias_id}"),
        "case {case:?}: expected the alias ARN to nest the minted id under the flow, got {body}"
    );
    assert_eq!(
        output(&outputs, case, "AliasRef", &body),
        format!("{alias_arn}{COMPOSITE}{flow_arn}"),
        "case {case:?}: expected Ref to publish the alias and its flow joined, got {body}"
    );
    assert_eq!(
        output(&outputs, case, "AliasFlowId", &body),
        flow_id,
        "case {case:?}: expected the alias to publish the flow's own id, got {body}"
    );

    let (status, alias) = get_flow_alias(&router, &flow_arn, &alias_arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the build-time plane to resolve the published alias \
         {alias_arn:?}, got {status} with {alias}"
    );
    assert_eq!(
        (
            alias["id"].as_str(),
            alias["name"].as_str(),
            alias["flowId"].as_str(),
            alias["routingConfiguration"][0]["flowVersion"].as_str(),
            alias["concurrencyConfiguration"]["type"].as_str(),
            alias["concurrencyConfiguration"]["maxConcurrency"].as_i64(),
        ),
        (
            Some(alias_id.as_str()),
            Some("live"),
            Some(flow_id.as_str()),
            Some(number.as_str()),
            Some("Automatic"),
            Some(4),
        ),
        "case {case:?}: expected the alias to route to the version the stack cut, got {alias}"
    );

    // Deleting the stack removes what it created: the handles it published stop resolving in the
    // owning service, which is the other half of the rule.
    let (status, deleted) = cloudformation(&router, "DeleteStack", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
    );
    let (reached, settled) = settled_status(&router, case, stack).await;
    assert!(
        reached.is_empty() || reached == "DELETE_COMPLETE",
        "case {case:?}: expected the delete to complete, got {reached:?} with {settled}"
    );
    let (status, gone) = get_flow_alias(&router, &flow_arn, &alias_arn).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the alias to be gone with its stack, got {status} with {gone}"
    );
    let (status, gone) = get_flow_version(&router, &flow_arn, &number).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the version to be gone with its stack, got {status} with {gone}"
    );
}

/// The `ResourceStatusReason` of the event `logical_id` reached `CREATE_FAILED` in, looked for
/// again until the stack has recorded it or [`SETTLE_DEADLINE`] passes.
///
/// Read from the `<member>` that carries the logical id, the status and the reason together, so a
/// reason is never read off another resource's event.
async fn failure_reason(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with {body}"
        );
        let recorded = members_of(&body).into_iter().find_map(|member| {
            let named = elements(member, "LogicalResourceId")
                .into_iter()
                .next()
                .is_some_and(|named| named == logical_id);
            let failed = elements(member, "ResourceStatus")
                .into_iter()
                .next()
                .is_some_and(|status| status == RESOURCE_CREATE_FAILED);
            (named && failed)
                .then(|| elements(member, "ResourceStatusReason").into_iter().next())
                .flatten()
                .filter(|reason| !reason.is_empty())
        });
        if let Some(reason) = recorded {
            return reason;
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: {logical_id} reported no {RESOURCE_CREATE_FAILED} reason within \
             {SETTLE_DEADLINE:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A declaration the owning service REFUSES fails its resource and rolls the deployment back,
/// quoting that service's own sentence with the diagnostic its SDK words for the refused call —
/// and nothing is left behind in that service.
///
/// The rows differ along how the refused declaration misses the rule the owning service states
/// for `defaultVariant` ("This value must match the name field in the relevant PromptVariant
/// object"): a default naming a variant the prompt does not carry, and a default stated with no
/// variants at all.
#[tokio::test]
async fn a_prompt_whose_default_variant_names_no_variant_rolls_the_stack_back() {
    // The fixed sentence that service words for this cross-member rule, and the SDK's own name
    // for the plane that refused the call.
    const REFUSAL: &str = "Default variant must be present in the variants list. \
                           Retry your request with the correct default variant.";
    const SDK_SERVICE: &str = "BedrockAgent";

    // (case, the stack, the declared properties)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a default variant naming a variant the prompt does not carry",
            "bedrock-prompt-wrong-default-stack",
            json!({
                "Name": "cfn-prompt-wrong-default",
                "DefaultVariant": "missing",
                "Variants": [declared_variant("primary")],
            }),
        ),
        (
            "a default variant stated with no variants at all",
            "bedrock-prompt-no-variants-stack",
            json!({
                "Name": "cfn-prompt-no-variants",
                "DefaultVariant": "primary",
            }),
        ),
    ];

    for (case, stack, properties) in rows {
        let router = build_router();
        let template = json!({
            "Resources": { "Prompt": { "Type": PROMPT, "Properties": properties } },
        })
        .to_string();
        deployed(&router, case, stack, &template, &[], ROLLBACK_COMPLETE).await;

        let reason = failure_reason(&router, case, stack, "Prompt").await;
        assert!(
            reason.contains(REFUSAL),
            "case {case:?}: expected the owning service's own sentence in the failure reason, \
             got {reason:?}"
        );
        assert!(
            reason.contains(&format!("(Service: {SDK_SERVICE}, Status Code: 400, Request ID: ")),
            "case {case:?}: expected the SDK's diagnostic of the refused call, got {reason:?}"
        );
        assert!(
            reason.contains("(SDK Attempt Count: "),
            "case {case:?}: expected the attempt count the SDK reports, got {reason:?}"
        );

        // Nothing was created: a refused create leaves the owning service holding no prompt, so
        // nothing resolves under the name the declaration asked for.
        let (status, listed) = bedrock(&router, "GET", "/prompts/").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListPrompts to answer, got {status} with {listed}"
        );
        let held = listed["promptSummaries"].as_array().map_or(0, Vec::len);
        assert_eq!(
            held, 0,
            "case {case:?}: expected the refused prompt to leave nothing behind, got {listed}"
        );
    }
}
