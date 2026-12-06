// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack operation reports when a declaration of an Amazon Bedrock Data
//! Automation resource carries, for a property that type's registry schema states an `enum` for,
//! a value that schema does not state — end to end over the two services' own wires.
//!
//! RULE: CloudFormation validates each declared resource against its resource type's registry
//! schema before invoking any provider, so a property that schema states an `enum` for admits
//! those values and no other, and a value outside the set fails the operation at that stage:
//! nothing is asked of the service that owns the resource, the stack rolls back, and the
//! diagnosis is the one `VALIDATION_ERROR` operation event recorded for the resource it failed
//! on — `ValidationName` `PROPERTY_VALIDATION`, `ValidationStatus` `FAILED`,
//! `ValidationFailureMode` `FAIL`, `ValidationStatusReason`
//! `<value> is not a valid enum value. Supported values: [<the set>]` and, as its
//! `ValidationPath`, the JSON pointer of the judged property in the submitted template.
//!
//! The rows differ along what the rule generalises over: which of the two types declares the
//! property, which property of it carries the value (a blueprint's `Type` and `BlueprintStage`, a
//! project's `ProjectStage` and `ProjectType`), how the value differs from one the schema states
//! (a name the set does not carry at all, a spelling that differs only in case), values the
//! schema does state (which deploy, including ones the report leading here did not cite), and a
//! declaration stating the property not at all, which carries no value for this question to
//! judge.
//!
//! A deployed row is read back through the owning service's own read by the ARN the stack
//! published, and a refused one leaves that service holding nothing: two crates have to agree for
//! either half to hold, so the suite lives here.
//!
//! Every wait is a wait for the stack's own CONDITION — its settled status, polled under a
//! generous deadline; nothing asserts how long a step took.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_provisions_bedrock_data_automation::{
    build_router, cloudformation, list_blueprints, read_resource, settled_stack, Kind,
};
use crate::query_wire::{elements, members_of, opt_element, outputs_of};

/// The two resource types under test.
const BLUEPRINT_TYPE: &str = "AWS::Bedrock::Blueprint";
const PROJECT_TYPE: &str = "AWS::Bedrock::DataAutomationProject";

/// The logical ids the templates below declare their resources under.
const BLUEPRINT: &str = "Blueprint";
const PROJECT: &str = "Project";

/// The validation CloudFormation names for the check that holds a declaration's properties to its
/// type's schema. Source: `state::property_validation::PROPERTY_VALIDATION`.
const PROPERTY_VALIDATION: &str = "PROPERTY_VALIDATION";

/// The `EventType` a validation result is reported under, from the model's `EventType` enum
/// (`smithy_query(query="shape", shape="EventType")` of the cloudformation model).
const VALIDATION_ERROR: &str = "VALIDATION_ERROR";

/// `OperationEvent$ValidationStatus` for a validation the declaration did not pass, and
/// `OperationEvent$ValidationFailureMode` for one whose failure was handled by FAILING the
/// operation.
const FAILED: &str = "FAILED";
const FAIL: &str = "FAIL";

/// The sets the two types' schemas state for the properties under test, in the order a refusal
/// lists them back. Sources, in Amazon Bedrock Data Automation's own model
/// (`smithy_query(query="shape", shape="Type,BlueprintStage,DataAutomationProjectStage,\
/// DataAutomationProjectType", model_path="services/\
/// service-com-amazonaws-bedrockdataautomation-amazonbedrockkeystonebuildtimeservice/\
/// smithy-model/\
/// com-amazonaws-bedrockdataautomation-amazonbedrockkeystonebuildtimeservice.json")`): `Type`,
/// `BlueprintStage`, `DataAutomationProjectStage` and `DataAutomationProjectType`.
const BLUEPRINT_TYPES: &str = "DOCUMENT, IMAGE, AUDIO, VIDEO";
const STAGES: &str = "DEVELOPMENT, LIVE";
const PROJECT_TYPES: &str = "ASYNC, SYNC";

/// A blueprint schema, as the text `BlueprintSchema` declares (a string of 1..100000
/// characters).
const SCHEMA_TEXT: &str = r#"{"class":"invoice","description":"An invoice"}"#;

/// How the schema validator reports a value outside the set its property's schema states.
/// Source: `state::property_validation::enum_properties::enum_failure_reason`.
fn not_a_valid_enum_value(value: &str, values: &str) -> String {
    format!("{value} is not a valid enum value. Supported values: [{values}]")
}

/// The JSON pointer of one judged property in the submitted template: the resource's own
/// declaration, its property document, and the property.
fn property_path(logical_id: &str, property: &str) -> String {
    format!("/Resources/{logical_id}/Properties/{property}")
}

/// The `StandardOutputConfiguration` a project declares, in the TEMPLATE's spelling — every
/// property is the API member of the same name with an upper-cased initial. Required of every
/// project's create, so every project row states it.
fn standard_output_configuration() -> Value {
    json!({
        "Document": {
            "Extraction": {
                "Granularity": { "Types": ["PAGE"] },
                "BoundingBox": { "State": "ENABLED" }
            },
            "GenerativeField": { "State": "ENABLED" }
        }
    })
}

/// A template declaring ONE blueprint under the properties `properties` states beside its name
/// and schema, publishing the ARN the owning service minted for it.
fn blueprint_template(name: &str, properties: &[(&str, &str)]) -> String {
    let mut declared = json!({"BlueprintName": name, "Schema": SCHEMA_TEXT});
    for (property, value) in properties {
        declared[*property] = json!(value);
    }
    json!({
        "Resources": { BLUEPRINT: { "Type": BLUEPRINT_TYPE, "Properties": declared } },
        "Outputs": { "ResourceArn": { "Value": { "Ref": BLUEPRINT } } }
    })
    .to_string()
}

/// A template declaring ONE project under the properties `properties` states beside its name and
/// output configuration, publishing the ARN the owning service minted for it.
fn project_template(name: &str, properties: &[(&str, &str)]) -> String {
    let mut declared = json!({
        "ProjectName": name,
        "StandardOutputConfiguration": standard_output_configuration(),
    });
    for (property, value) in properties {
        declared[*property] = json!(value);
    }
    json!({
        "Resources": { PROJECT: { "Type": PROJECT_TYPE, "Properties": declared } },
        "Outputs": { "ResourceArn": { "Value": { "Ref": PROJECT } } }
    })
    .to_string()
}

/// One row: the declaration submitted, and what the validation stage must make of it.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// Which type the row declares, which decides the logical id, the owning service's read and
    /// the ARN form the stack publishes.
    kind: Kind,
    template: String,
    /// The `(property, rejected value, the set the schema states)` the stage must refuse, or
    /// `None` for a declaration every judged value of which the schema admits.
    refused: Option<(&'static str, &'static str, &'static str)>,
    /// Whether the declaration is one the owning service then deploys, which only a declaration
    /// of values the schema states AND of a shape that service accepts is.
    deployed: bool,
    /// The members the owning service's own read must report for a row it deploys, as
    /// (member, value) — empty for a row nothing created.
    reported: &'static [(&'static str, &'static str)],
}

fn rows() -> Vec<Row> {
    vec![
        // The recorded shape: a blueprint whose kind of content the schema does not state.
        Row {
            case: "a blueprint whose kind of content the schema does not state",
            stack: "bda-validation-blueprint-type",
            kind: Kind::Blueprint,
            template: blueprint_template("cfn-refused-blueprint", &[("Type", "TEXT")]),
            refused: Some(("Type", "TEXT", BLUEPRINT_TYPES)),
            deployed: false,
            reported: &[],
        },
        // ...a kind differing from one the schema states only in CASE: the set is the schema's
        // spelling, so this is as much outside it as a name it does not carry at all.
        Row {
            case: "a blueprint kind differing from one the schema states only in case",
            stack: "bda-validation-blueprint-type-case",
            kind: Kind::Blueprint,
            template: blueprint_template("cfn-lowercase-blueprint", &[("Type", "document")]),
            refused: Some(("Type", "document", BLUEPRINT_TYPES)),
            deployed: false,
            reported: &[],
        },
        // ...another property of the SAME type, whose schema states another set: the stage
        // reports the property it judged.
        Row {
            case: "a blueprint in a stage the schema does not state",
            stack: "bda-validation-blueprint-stage",
            kind: Kind::Blueprint,
            template: blueprint_template(
                "cfn-drafted-blueprint",
                &[("Type", "IMAGE"), ("BlueprintStage", "DRAFT")],
            ),
            refused: Some(("BlueprintStage", "DRAFT", STAGES)),
            deployed: false,
            reported: &[],
        },
        // A kind the schema states that the report leading here did not cite: the declaration
        // passes this question and the blueprint is created in the service that owns it.
        Row {
            case: "a blueprint of the last kind the schema states",
            stack: "bda-validation-blueprint-video",
            kind: Kind::Blueprint,
            template: blueprint_template("cfn-video-blueprint", &[("Type", "VIDEO")]),
            refused: None,
            deployed: true,
            reported: &[("blueprintName", "cfn-video-blueprint"), ("type", "VIDEO")],
        },
        // ...and both properties stating values the schema does state.
        Row {
            case: "a blueprint of a kind and in a stage the schema states",
            stack: "bda-validation-blueprint-live",
            kind: Kind::Blueprint,
            template: blueprint_template(
                "cfn-live-blueprint",
                &[("Type", "AUDIO"), ("BlueprintStage", "LIVE")],
            ),
            refused: None,
            deployed: true,
            reported: &[
                ("blueprintName", "cfn-live-blueprint"),
                ("type", "AUDIO"),
                ("blueprintStage", "LIVE"),
            ],
        },
        // A declaration stating neither of the judged properties carries no value for this
        // question to judge, so this stage reports nothing about it — whatever the service that
        // owns the resource then makes of the declaration (its create requires the kind, so it
        // refuses this one itself, on the resource).
        Row {
            case: "a blueprint stating no kind at all",
            stack: "bda-validation-blueprint-absent",
            kind: Kind::Blueprint,
            template: blueprint_template("cfn-untyped-blueprint", &[]),
            refused: None,
            deployed: false,
            reported: &[],
        },
        // The same question asked of the OTHER type, over each of the two sets its schema
        // states.
        Row {
            case: "a project in a stage the schema does not state",
            stack: "bda-validation-project-stage",
            kind: Kind::Project,
            template: project_template(
                "cfn-refused-project",
                &[("ProjectStage", "PRODUCTION")],
            ),
            refused: Some(("ProjectStage", "PRODUCTION", STAGES)),
            deployed: false,
            reported: &[],
        },
        Row {
            case: "a project of a kind of inference the schema does not state",
            stack: "bda-validation-project-type",
            kind: Kind::Project,
            template: project_template("cfn-batch-project", &[("ProjectType", "BATCH")]),
            refused: Some(("ProjectType", "BATCH", PROJECT_TYPES)),
            deployed: false,
            reported: &[],
        },
        Row {
            case: "a project in a stage and of a kind the schema states",
            stack: "bda-validation-project-live",
            kind: Kind::Project,
            template: project_template(
                "cfn-live-project",
                &[("ProjectStage", "LIVE"), ("ProjectType", "SYNC")],
            ),
            refused: None,
            deployed: true,
            reported: &[("projectName", "cfn-live-project"), ("projectStage", "LIVE")],
        },
    ]
}

/// The logical id the row's template declares its resource under.
fn logical_id(kind: Kind) -> &'static str {
    match kind {
        Kind::Blueprint => BLUEPRINT,
        Kind::Project | Kind::Library => PROJECT,
    }
}

/// One validation result as a client reads it off `DescribeEvents`.
type ValidationRow = (String, String, String, String, String, String, String);

/// The validation RESULTS `DescribeEvents` reports for `stack`: one tuple per operation event
/// whose `EventType` is `VALIDATION_ERROR`, paged over the whole operation log.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<ValidationRow> {
    let mut found = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let token = next.clone().unwrap_or_default();
        let mut members = vec![("StackName", stack)];
        if next.is_some() {
            members.push(("NextToken", token.as_str()));
        }
        let (status, body) = cloudformation(router, "DescribeEvents", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the operation's events must be readable, got {status} {body}"
        );
        found.extend(
            members_of(&body)
                .iter()
                .filter(|event| {
                    elements(event, "EventType").first().map(String::as_str) == Some(VALIDATION_ERROR)
                })
                .map(|event| {
                    let read = |name: &str| {
                        elements(event, name).first().cloned().unwrap_or_default()
                    };
                    (
                        read("LogicalResourceId"),
                        read("EventType"),
                        read("ValidationName"),
                        read("ValidationStatus"),
                        read("ValidationFailureMode"),
                        read("ValidationStatusReason"),
                        read("ValidationPath"),
                    )
                }),
        );
        next = opt_element(&body, "NextToken");
        if next.is_none() {
            return found;
        }
    }
}

/// The one validation result a refused declaration owes.
fn expected_result(
    kind: Kind,
    property: &str,
    rejected: &str,
    values: &str,
) -> Vec<ValidationRow> {
    vec![(
        logical_id(kind).to_string(),
        VALIDATION_ERROR.to_string(),
        PROPERTY_VALIDATION.to_string(),
        FAILED.to_string(),
        FAIL.to_string(),
        not_a_valid_enum_value(rejected, values),
        property_path(logical_id(kind), property),
    )]
}

/// How many events `stack` recorded about its DECLARED resource, which is how a declaration
/// refused before provisioning is told from one that was deployed: the refused operation asks
/// nothing of any owning service, so no resource of the stack reports an event of its own.
async fn resource_events(router: &MultiServiceRouter, case: &str, stack: &str, at: &str) -> usize {
    let (status, body) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the stack's events must be readable, got {status} {body}"
    );
    members_of(&body)
        .iter()
        .filter(|event| {
            elements(event, "LogicalResourceId")
                .first()
                .map(String::as_str)
                == Some(at)
        })
        .count()
}

/// Every row: a value outside the set its type's schema states fails the stack before anything is
/// provisioned — the validation result naming the resource, the rejected value, the set and the
/// property's own pointer, no resource event at all and nothing held in the owning service —
/// while a declaration of values the schema states is deployed and read back there.
#[tokio::test]
async fn a_data_automation_property_outside_its_schemas_enum_rolls_the_stack_back() {
    for row in rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own declaration, not what
        // another row left behind.
        let router = build_router();

        let (status, created) = cloudformation(
            &router,
            "CreateStack",
            &[("StackName", row.stack), ("TemplateBody", &row.template)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {status} {created}"
        );

        let (status, described) = settled_stack(&router, row.stack).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks must answer 200, got {status} {described}"
        );
        let settled = opt_element(&described, "StackStatus").unwrap_or_default();

        let results = validation_results(&router, case, row.stack).await;
        let expected = row
            .refused
            .map(|(property, rejected, values)| {
                expected_result(row.kind, property, rejected, values)
            })
            .unwrap_or_default();
        assert_eq!(
            results, expected,
            "case {case:?}: expected the validation results {expected:?}, got {results:?}"
        );

        let events = resource_events(&router, case, row.stack, logical_id(row.kind)).await;
        if row.refused.is_some() {
            assert_eq!(
                settled, "ROLLBACK_COMPLETE",
                "case {case:?}: expected the refused declaration to roll the stack back, got \
                 {settled:?} ({described})"
            );
            assert_eq!(
                events, 0,
                "case {case:?}: a refusal before provisioning must record no resource event, got \
                 {events} of them"
            );
            assert!(
                outputs_of(&described).is_empty(),
                "case {case:?}: expected no output for a resource nothing created, got {described}"
            );
            // Nothing was asked of Amazon Bedrock Data Automation: it holds no blueprint, and a
            // project row created none either — the stack published no identity at all.
            assert!(
                list_blueprints(&router).await.is_empty(),
                "case {case:?}: a refusal before provisioning must leave no blueprint behind"
            );
        }
        if !row.deployed {
            assert_ne!(
                settled, "CREATE_COMPLETE",
                "case {case:?}: expected the declaration not to be deployed, got {described}"
            );
            continue;
        }

        assert_eq!(
            settled, "CREATE_COMPLETE",
            "case {case:?}: expected the declaration the schema admits to be deployed, got \
             {settled:?} ({described})"
        );
        assert!(
            events > 0,
            "case {case:?}: expected the deployed resource to record events of its own, got none"
        );
        let arn = outputs_of(&described)
            .get("ResourceArn")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no ResourceArn output in {described}"));
        let held = read_resource(&router, row.kind, &arn)
            .await
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the owning service to hold the published {arn:?}")
            });
        for (member, value) in row.reported {
            assert_eq!(
                held.get(*member).and_then(Value::as_str),
                Some(*value),
                "case {case:?}: expected the read to report {member:?} as {value:?}, got {held}"
            );
        }
    }
}

/// The same question asked of an UPDATE: a stack deployed under a kind the schema states, then
/// re-declared with one it does not. The update is refused at the same stage, rolls back, reports
/// exactly one validation result about the property it refused, and leaves the blueprint Amazon
/// Bedrock Data Automation holds exactly as the create made it.
#[tokio::test]
async fn an_update_to_a_blueprint_kind_outside_the_enum_is_refused_and_rolled_back() {
    let case = "an update changing a blueprint's kind to one the schema does not state";
    let router = build_router();
    let stack = "bda-validation-updated";

    let (status, created) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", stack),
            (
                "TemplateBody",
                &blueprint_template("cfn-updated-blueprint", &[("Type", "DOCUMENT")]),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must answer 200, got {status} {created}"
    );
    let (_, described) = settled_stack(&router, stack).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the stack to be created, got {described}"
    );
    let arn = outputs_of(&described)
        .get("ResourceArn")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no ResourceArn output in {described}"));

    let (status, updated) = cloudformation(
        &router,
        "UpdateStack",
        &[
            ("StackName", stack),
            (
                "TemplateBody",
                &blueprint_template("cfn-updated-blueprint", &[("Type", "SPREADSHEET")]),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateStack must answer 200 — the request itself is valid — got {status} \
         {updated}"
    );

    let (_, described) = settled_stack(&router, stack).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("UPDATE_ROLLBACK_COMPLETE"),
        "case {case:?}: expected the refused update to roll back, got {described}"
    );

    let results = validation_results(&router, case, stack).await;
    let expected = expected_result(Kind::Blueprint, "Type", "SPREADSHEET", BLUEPRINT_TYPES);
    assert_eq!(
        results, expected,
        "case {case:?}: expected the validation results {expected:?}, got {results:?}"
    );

    // Nothing was asked of Amazon Bedrock Data Automation: the blueprint it holds is still the
    // one the create made.
    let held = read_resource(&router, Kind::Blueprint, &arn)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected the owning service to hold {arn:?}"));
    assert_eq!(
        held.get("type").and_then(Value::as_str),
        Some("DOCUMENT"),
        "case {case:?}: expected the refused update to leave the blueprint as it was, got {held}"
    );
}
