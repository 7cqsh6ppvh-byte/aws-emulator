// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the Entity Resolution ID-mapping-workflow create/read
//! loop.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a
//! restJson1 request signed for the `entityresolution` signing name, through the
//! harness the sibling `schema_mapping_workflow_lifecycle` suite owns — so what is
//! asserted is what an AWS SDK client would see, not an internal function's return
//! value.
//!
//! The rule under test: `CreateIdMappingWorkflow` mints the resource's ARN, PERSISTS
//! the whole configuration the request carried together with its `createdAt`/
//! `updatedAt` stamps, and `GetIdMappingWorkflow` serves that stored record
//! field-for-field; the `workflowName` is the resource's unique key, so a second
//! create under the same name is refused and changes nothing, and a name nothing was
//! created under reads as not-found.
//!
//! Each table row differs along what the rule generalises over rather than repeating
//! one recorded request: the `idMappingType` over the whole modelled catalog, the
//! rule-based enums over their whole catalogs, the number of input sources over the
//! modelled `length` minimum, a middle value and the maximum, the number of rules over
//! its modelled maximum, the `workflowName` over every character class the modelled
//! pattern admits at both length bounds, and every optional member over absent,
//! present and empty.
//!
//! Beside the create/read loop this suite covers the workflow's RUNS, which are
//! addressed on the workflow itself: `StartIdMappingJob` mints the modelled `jobId`,
//! PERSISTS the job against the workflow with the `jobType` it runs with — the one the
//! start named, else the one the workflow's own `incrementalRunConfig` makes the
//! default — and `GetIdMappingJob` and `ListIdMappingJobs` serve that stored job as the
//! clock-driven lifecycle `QUEUED` -> `RUNNING` -> a terminal status reaches it. A
//! workflow that was never created mints nothing, a workflow with a job in progress
//! refuses a second start, and a run whose input tables this suite catalogues nowhere
//! ends `FAILED` carrying the reason rather than reporting a success nothing produced —
//! the sibling `core/router` ID-mapping-run suite is the one that mounts the catalog and
//! the object store and reaches `SUCCEEDED` with the table it wrote.

use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::schema_mapping_workflow_lifecycle::{
    account_id, expected_arn, glue_table_arn, role_arn, string_member, timestamp_member, Emulator,
    Reply, REGION,
};

/// `POST /idmappingworkflows` — `CreateIdMappingWorkflow`'s modelled HTTP binding
/// (`smithy_query(query="operation",operation="CreateIdMappingWorkflow")`).
pub(crate) async fn create_id_mapping_workflow(emulator: &Emulator, request: &Value) -> Reply {
    emulator
        .call("POST", "/idmappingworkflows", Some(request))
        .await
}

/// `GET /idmappingworkflows/{workflowName}` — `GetIdMappingWorkflow`'s modelled HTTP
/// binding.
pub(crate) async fn get_id_mapping_workflow(emulator: &Emulator, workflow_name: &str) -> Reply {
    emulator
        .call("GET", &format!("/idmappingworkflows/{workflow_name}"), None)
        .await
}

/// The values `IdMappingType` accepts on the wire, from
/// `smithy_query(query="shape",shape="IdMappingType")`. Every entry is exercised by
/// the table below. `pub(crate)` so the sibling ID-namespace suite spans the SAME
/// catalog from this one declaration.
pub(crate) const ID_MAPPING_TYPES: &[&str] = &["PROVIDER", "RULE_BASED"];

/// The values `IdMappingWorkflowRuleDefinitionType` accepts on the wire, from
/// `smithy_query(query="shape",shape="IdMappingRuleBasedProperties")`.
pub(crate) const RULE_DEFINITION_TYPES: &[&str] = &["SOURCE", "TARGET"];

/// The values `AttributeMatchingModel` accepts on the wire, same source.
pub(crate) const ATTRIBUTE_MATCHING_MODELS: &[&str] = &["MANY_TO_MANY", "ONE_TO_ONE"];

/// The values `RecordMatchingModel` accepts on the wire, from
/// `smithy_query(query="shape",shape="RecordMatchingModel")`.
pub(crate) const RECORD_MATCHING_MODELS: &[&str] =
    &["ONE_SOURCE_TO_ONE_TARGET", "MANY_SOURCE_TO_ONE_TARGET"];

/// The values `IdNamespaceType` accepts on `IdMappingWorkflowInputSource$type`, from
/// `smithy_query(query="shape",shape="IdMappingWorkflowInputSource")`. `pub(crate)`
/// so the sibling ID-namespace suite spans the SAME catalog from this one declaration.
pub(crate) const ID_NAMESPACE_TYPES: &[&str] = &["SOURCE", "TARGET"];

/// A `ProviderServiceArn`, which is modelled with an EMPTY account segment:
/// `^arn:(aws|…):(entityresolution):(<region>)::providerservice/<provider>/<service>$`
/// (`smithy_query(query="shape",shape="ProviderProperties")`). `pub(crate)` so the
/// sibling ID-namespace suite builds the same ARN from this one helper.
pub(crate) fn provider_service_arn(provider: &str, service: &str) -> String {
    format!("arn:aws:entityresolution:{REGION}::providerservice/{provider}/{service}")
}

/// A customer KMS key ARN for `IdMappingWorkflowOutputSource$KMSArn`, whose modelled
/// pattern is `^arn:aws:kms:.*:[0-9]+:.*$`.
pub(crate) fn kms_arn() -> String {
    format!("arn:aws:kms:{REGION}:{}:key/er-output", account_id())
}

/// One `CreateIdMappingWorkflow` request, held as its PIECES rather than as a literal
/// body: the request is assembled from the same values the assertions expect, so the
/// two cannot drift.
struct WorkflowCase {
    case: &'static str,
    workflow_name: String,
    /// `IdMappingWorkflowInputSourceConfig`, modelled `length 1..20` and @required.
    input_source_config: Value,
    /// `IdMappingTechniques`, @required.
    id_mapping_techniques: Value,
    /// `description` is optional on both the create and the read, so absent stays
    /// absent.
    description: Option<String>,
    /// `outputSourceConfig` is optional with NO modelled default (`length 1..1`).
    output_source_config: Option<Value>,
    /// `incrementalRunConfig` is optional with no modelled default.
    incremental_run_config: Option<Value>,
    /// What the request sends for `roleArn`. The member is modelled with
    /// `default: ""`, so `None` here means "the caller sent none" and the service must
    /// answer the empty string for it.
    role_arn: Option<String>,
    /// `tags` is input-only on the create; only `GetIdMappingWorkflow` models it back.
    tags: Option<Value>,
}

impl WorkflowCase {
    /// The request body, assembled so an absent optional member really is absent.
    fn request(&self) -> Value {
        let mut request = Map::new();
        request.insert("workflowName".to_string(), json!(self.workflow_name));
        request.insert(
            "inputSourceConfig".to_string(),
            self.input_source_config.clone(),
        );
        request.insert(
            "idMappingTechniques".to_string(),
            self.id_mapping_techniques.clone(),
        );
        if let Some(description) = &self.description {
            request.insert("description".to_string(), json!(description));
        }
        if let Some(output_source_config) = &self.output_source_config {
            request.insert(
                "outputSourceConfig".to_string(),
                output_source_config.clone(),
            );
        }
        if let Some(incremental_run_config) = &self.incremental_run_config {
            request.insert(
                "incrementalRunConfig".to_string(),
                incremental_run_config.clone(),
            );
        }
        if let Some(role_arn) = &self.role_arn {
            request.insert("roleArn".to_string(), json!(role_arn));
        }
        if let Some(tags) = &self.tags {
            request.insert("tags".to_string(), tags.clone());
        }
        Value::Object(request)
    }

    /// The `roleArn` the service must answer: what the request carried, or the
    /// modelled `default: ""` when it carried none.
    fn served_role_arn(&self) -> &str {
        self.role_arn.as_deref().unwrap_or("")
    }
}

/// A rule-based `IdMappingTechniques`, with each enum taken from its own catalog.
pub(crate) fn rule_based(
    rule_definition_type: &str,
    attribute_matching_model: &str,
    record_matching_model: &str,
    rules: Option<Value>,
) -> Value {
    let mut properties = Map::new();
    properties.insert(
        "ruleDefinitionType".to_string(),
        json!(rule_definition_type),
    );
    properties.insert(
        "attributeMatchingModel".to_string(),
        json!(attribute_matching_model),
    );
    properties.insert(
        "recordMatchingModel".to_string(),
        json!(record_matching_model),
    );
    if let Some(rules) = rules {
        properties.insert("rules".to_string(), rules);
    }
    json!({ "idMappingType": "RULE_BASED", "ruleBasedProperties": Value::Object(properties) })
}

/// The table. Rows span the modelled catalogs and bounds described in the module doc.
fn workflow_cases() -> Vec<WorkflowCase> {
    // The modelled `IdMappingWorkflowInputSourceConfig` maximum of 20 sources, built
    // so each entry is a distinct source rather than one row repeated: the ARN form
    // alternates between the two the modelled `InputSourceARN` pattern admits here
    // (a Glue table and an Entity Resolution ID namespace) and the `type` alternates
    // over the whole `IdNamespaceType` catalog.
    let widest: Vec<Value> = (0..20)
        .map(|index| {
            let namespace_type = ID_NAMESPACE_TYPES[index % ID_NAMESPACE_TYPES.len()];
            if index % 2 == 0 {
                json!({
                    "inputSourceARN": glue_table_arn(&format!("table_{index}")),
                    "schemaName": format!("schema_{index}"),
                    "type": namespace_type,
                })
            } else {
                json!({
                    "inputSourceARN": expected_arn("idnamespace", &format!("ns_{index}")),
                    "type": namespace_type,
                })
            }
        })
        .collect();

    // The modelled `RuleList` maximum of 25 rules, each with its own matching keys.
    let many_rules: Vec<Value> = (0..25)
        .map(|index| {
            json!({
                "ruleName": format!("rule {index}"),
                "matchingKeys": [format!("key_{index}"), "email"],
            })
        })
        .collect();

    vec![
        WorkflowCase {
            case: "rule-based, the modelled minimum of one input source, no optional members",
            workflow_name: "customers".to_string(),
            input_source_config: json!([{
                "inputSourceARN": glue_table_arn("customers"),
                "schemaName": "customers",
                "type": ID_NAMESPACE_TYPES[0],
            }]),
            id_mapping_techniques: rule_based(
                RULE_DEFINITION_TYPES[0],
                ATTRIBUTE_MATCHING_MODELS[0],
                RECORD_MATCHING_MODELS[0],
                Some(json!([{ "ruleName": "by email", "matchingKeys": ["email"] }])),
            ),
            description: None,
            output_source_config: None,
            incremental_run_config: None,
            role_arn: None,
            tags: None,
        },
        WorkflowCase {
            case: "provider-based with every optional member present",
            workflow_name: "crm_people-1".to_string(),
            input_source_config: json!([
                {
                    "inputSourceARN": expected_arn("idnamespace", "crm-source"),
                    "type": ID_NAMESPACE_TYPES[0],
                },
                {
                    "inputSourceARN": expected_arn("idnamespace", "crm-target"),
                    "schemaName": "crm_people-1",
                    "type": ID_NAMESPACE_TYPES[1],
                },
            ]),
            id_mapping_techniques: json!({
                "idMappingType": ID_MAPPING_TYPES[0],
                "providerProperties": {
                    "providerServiceArn": provider_service_arn("testprovider", "assignment"),
                    "providerConfiguration": {
                        "targetIdentifier": "unique_id",
                        "attributes": ["email", "phone"],
                        "maximumMatches": 7,
                        "strict": true,
                    },
                    "intermediateSourceConfiguration": {
                        "intermediateS3Path": "s3://er-intermediate/crm",
                    },
                },
            }),
            description: Some("people mapped from the CRM".to_string()),
            output_source_config: Some(json!([{
                "outputS3Path": "s3://er-output/crm",
                "KMSArn": kms_arn(),
            }])),
            incremental_run_config: Some(json!({ "incrementalRunType": "ON_DEMAND" })),
            role_arn: Some(role_arn()),
            tags: Some(json!({ "team": "identity", "env": "test" })),
        },
        WorkflowCase {
            case: "rule-based TARGET / ONE_TO_ONE / MANY_SOURCE_TO_ONE_TARGET, with the \
                   empty description, empty tags and the explicitly empty roleArn the \
                   modelled default admits",
            workflow_name: "DEVICES0".to_string(),
            input_source_config: json!([{
                "inputSourceARN": glue_table_arn("devices"),
            }]),
            id_mapping_techniques: rule_based(
                RULE_DEFINITION_TYPES[1],
                ATTRIBUTE_MATCHING_MODELS[1],
                RECORD_MATCHING_MODELS[1],
                None,
            ),
            description: Some(String::new()),
            output_source_config: Some(json!([{ "outputS3Path": "s3://er-output/devices" }])),
            incremental_run_config: Some(json!({})),
            role_arn: Some(String::new()),
            tags: Some(json!({})),
        },
        WorkflowCase {
            case: "the modelled maximum of 20 input sources",
            workflow_name: "widest".to_string(),
            input_source_config: Value::Array(widest),
            id_mapping_techniques: rule_based(
                RULE_DEFINITION_TYPES[0],
                ATTRIBUTE_MATCHING_MODELS[1],
                RECORD_MATCHING_MODELS[0],
                Some(json!([{ "ruleName": "wide", "matchingKeys": ["id"] }])),
            ),
            description: Some("twenty sources".to_string()),
            output_source_config: None,
            incremental_run_config: None,
            role_arn: Some(role_arn()),
            tags: Some(json!({ "sources": "20" })),
        },
        WorkflowCase {
            case: "a one-character workflowName at the modelled length minimum, with the \
                   modelled maximum of 25 rules",
            workflow_name: "a".to_string(),
            input_source_config: json!([{
                "inputSourceARN": glue_table_arn("a"),
                "schemaName": "a",
                "type": ID_NAMESPACE_TYPES[1],
            }]),
            id_mapping_techniques: rule_based(
                RULE_DEFINITION_TYPES[1],
                ATTRIBUTE_MATCHING_MODELS[0],
                RECORD_MATCHING_MODELS[1],
                Some(Value::Array(many_rules)),
            ),
            description: None,
            output_source_config: None,
            incremental_run_config: None,
            role_arn: None,
            tags: None,
        },
        WorkflowCase {
            case: "workflowName at the modelled length maximum of 255 and description at \
                   its maximum of 255",
            workflow_name: "w".repeat(255),
            input_source_config: json!([{
                "inputSourceARN": glue_table_arn("widest_name"),
                "schemaName": "s".repeat(255),
            }]),
            id_mapping_techniques: rule_based(
                RULE_DEFINITION_TYPES[0],
                ATTRIBUTE_MATCHING_MODELS[1],
                RECORD_MATCHING_MODELS[1],
                None,
            ),
            description: Some("d".repeat(255)),
            output_source_config: Some(json!([{
                "outputS3Path": "s3://er-output/longest",
                "KMSArn": kms_arn(),
            }])),
            incremental_run_config: Some(json!({ "incrementalRunType": "ON_DEMAND" })),
            role_arn: Some(String::new()),
            tags: Some(json!({ "length": "255" })),
        },
    ]
}

/// The members `CreateIdMappingWorkflow` and `GetIdMappingWorkflow` both model, which
/// must therefore be identical: both are served from the one stored record.
const SHARED_MEMBERS: &[&str] = &[
    "workflowName",
    "workflowArn",
    "description",
    "inputSourceConfig",
    "outputSourceConfig",
    "idMappingTechniques",
    "incrementalRunConfig",
    "roleArn",
];

/// Assert the configuration members of `body` are the ones `case` asked for.
fn assert_configuration(label: &str, source: &str, case: &WorkflowCase, body: &Value) {
    assert_eq!(
        string_member(body, "workflowName"),
        case.workflow_name,
        "case {label:?}: {source} must answer the stored workflowName, got {body:?}"
    );
    assert_eq!(
        string_member(body, "workflowArn"),
        expected_arn("idmappingworkflow", &case.workflow_name),
        "case {label:?}: {source} must answer the generated idmappingworkflow ARN, got {body:?}"
    );
    assert_eq!(
        body.get("description").and_then(Value::as_str),
        case.description.as_deref(),
        "case {label:?}: {source} must answer the stored description, got {body:?}"
    );
    assert_eq!(
        body.get("inputSourceConfig"),
        Some(&case.input_source_config),
        "case {label:?}: {source} must answer the stored inputSourceConfig, got {body:?}"
    );
    assert_eq!(
        body.get("outputSourceConfig"),
        case.output_source_config.as_ref(),
        "case {label:?}: {source} must answer the stored outputSourceConfig, got {body:?}"
    );
    assert_eq!(
        body.get("idMappingTechniques"),
        Some(&case.id_mapping_techniques),
        "case {label:?}: {source} must answer the stored idMappingTechniques, got {body:?}"
    );
    assert_eq!(
        body.get("incrementalRunConfig"),
        case.incremental_run_config.as_ref(),
        "case {label:?}: {source} must answer the stored incrementalRunConfig, got {body:?}"
    );
    assert_eq!(
        body.get("roleArn").and_then(Value::as_str).unwrap_or(""),
        case.served_role_arn(),
        "case {label:?}: {source} must answer the stored roleArn, got {body:?}"
    );
}

#[tokio::test]
async fn create_id_mapping_workflow_persists_a_record_get_id_mapping_workflow_reads_it_back() {
    let emulator = Emulator::new();

    for case in workflow_cases() {
        let label = case.case;
        let name = &case.workflow_name;

        let created = create_id_mapping_workflow(&emulator, &case.request()).await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: expected HTTP 200 from CreateIdMappingWorkflow, got {created:?}"
        );
        assert_configuration(label, "CreateIdMappingWorkflow", &case, &created.body);
        // `CreateIdMappingWorkflowOutput` models neither the stamps nor the tags, so
        // neither may appear on the create response.
        for absent in ["createdAt", "updatedAt", "tags"] {
            assert!(
                created.body.get(absent).is_none(),
                "case {label:?}: CreateIdMappingWorkflowOutput models no {absent}, got {:?}",
                created.body
            );
        }

        // The round trip: the reader clones what the writer stored.
        let read = get_id_mapping_workflow(&emulator, name).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: expected HTTP 200 from GetIdMappingWorkflow, got {read:?}"
        );
        assert_configuration(label, "GetIdMappingWorkflow", &case, &read.body);
        assert_eq!(
            read.body.get("tags"),
            case.tags.as_ref(),
            "case {label:?}: GetIdMappingWorkflow must answer the stored tags, got {:?}",
            read.body
        );

        // Both responses come from the one stored record, so every member the two
        // operations share is the same value.
        for member in SHARED_MEMBERS {
            assert_eq!(
                created.body.get(member),
                read.body.get(member),
                "case {label:?}: member {member:?} differs between create and read: {:?} vs {:?}",
                created.body,
                read.body
            );
        }

        // A freshly created workflow has not been updated since, and both stamps are
        // stable across reads (nothing is re-derived per call).
        let created_at = timestamp_member(&read.body, "createdAt");
        let updated_at = timestamp_member(&read.body, "updatedAt");
        assert!(
            created_at > 0.0,
            "case {label:?}: expected a real createdAt, got {created_at}"
        );
        assert_eq!(
            created_at, updated_at,
            "case {label:?}: a workflow never updated must carry equal stamps, got \
             {created_at} and {updated_at}"
        );

        // A read changes nothing a later caller sees.
        let again = get_id_mapping_workflow(&emulator, name).await;
        assert_eq!(
            again.body, read.body,
            "case {label:?}: two consecutive reads must answer identically, got {again:?}"
        );
    }
}

#[tokio::test]
async fn a_duplicate_workflow_name_conflicts_and_leaves_the_stored_record_untouched() {
    let emulator = Emulator::new();

    for case in workflow_cases() {
        let label = case.case;
        let request = case.request();
        let created = create_id_mapping_workflow(&emulator, &request).await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: expected HTTP 200 from the first create, got {created:?}"
        );

        let before = get_id_mapping_workflow(&emulator, &case.workflow_name).await;
        let duplicate = create_id_mapping_workflow(&emulator, &request).await;
        assert_eq!(
            duplicate.status, 400,
            "case {label:?}: a duplicate workflowName must be refused, got {duplicate:?}"
        );
        assert_eq!(
            duplicate.error_code.as_deref(),
            Some("ConflictException"),
            "case {label:?}: expected ConflictException, got {:?}",
            duplicate.error_code
        );

        let after = get_id_mapping_workflow(&emulator, &case.workflow_name).await;
        assert_eq!(
            after.body, before.body,
            "case {label:?}: a refused create must leave the stored record untouched, got \
             {after:?}"
        );
    }
}

#[tokio::test]
async fn an_unknown_workflow_name_reads_as_not_found() {
    let emulator = Emulator::new();

    // One workflow exists, so a miss is a real lookup miss and not an empty store.
    let seed = &workflow_cases()[0];
    let created = create_id_mapping_workflow(&emulator, &seed.request()).await;
    assert_eq!(
        created.status, 200,
        "seeding the store failed: {created:?}"
    );

    // Names spanning what the modelled `EntityName` pattern `^[a-zA-Z_0-9-]*$` admits,
    // at both its length bounds — none of them created.
    let missing = [
        "z".to_string(),
        "MISSING".to_string(),
        "no_such-workflow-0".to_string(),
        "m".repeat(255),
        // The name of a MATCHING workflow is a different namespace, so creating one
        // under this name must not make the ID mapping reader find it.
        "shared-name".to_string(),
    ];
    emulator.seed_schema_mapping("customers").await;
    let matching = json!({
        "workflowName": "shared-name",
        "inputSourceConfig": [
            { "inputSourceARN": glue_table_arn("customers"), "schemaName": "customers" },
        ],
        "outputSourceConfig": [{
            "outputS3Path": "s3://er-output/shared",
            "output": [{ "name": "id" }],
        }],
        "resolutionTechniques": { "resolutionType": "ML_MATCHING" },
        "roleArn": role_arn(),
    });
    let seeded_matching = emulator.create_matching_workflow(&matching).await;
    assert_eq!(
        seeded_matching.status, 200,
        "seeding the matching workflow failed: {seeded_matching:?}"
    );

    for name in &missing {
        let reply = get_id_mapping_workflow(&emulator, name).await;
        assert_eq!(
            reply.status, 404,
            "case {name:?}: an uncreated workflow must read as not found, got {reply:?}"
        );
        assert_eq!(
            reply.error_code.as_deref(),
            Some("ResourceNotFoundException"),
            "case {name:?}: expected ResourceNotFoundException, got {:?}",
            reply.error_code
        );
    }
}

#[tokio::test]
async fn an_id_mapping_workflow_and_a_matching_workflow_may_share_a_name() {
    let emulator = Emulator::new();
    let name = "shared-name";

    let id_mapping = WorkflowCase {
        case: "a name used by both workflow kinds",
        workflow_name: name.to_string(),
        input_source_config: json!([{
            "inputSourceARN": expected_arn("idnamespace", "source"),
            "type": ID_NAMESPACE_TYPES[0],
        }]),
        id_mapping_techniques: rule_based(
            RULE_DEFINITION_TYPES[0],
            ATTRIBUTE_MATCHING_MODELS[0],
            RECORD_MATCHING_MODELS[0],
            None,
        ),
        description: Some("the ID mapping one".to_string()),
        output_source_config: None,
        incremental_run_config: None,
        role_arn: Some(role_arn()),
        tags: None,
    };
    let matching = json!({
        "workflowName": name,
        "description": "the matching one",
        "inputSourceConfig": [
            { "inputSourceARN": glue_table_arn("customers"), "schemaName": "customers" },
        ],
        "outputSourceConfig": [{
            "outputS3Path": "s3://er-output/shared",
            "output": [{ "name": "id" }],
        }],
        "resolutionTechniques": { "resolutionType": "ML_MATCHING" },
        "roleArn": role_arn(),
    });

    emulator.seed_schema_mapping("customers").await;
    let created_matching = emulator.create_matching_workflow(&matching).await;
    assert_eq!(
        created_matching.status, 200,
        "expected HTTP 200 from CreateMatchingWorkflow, got {created_matching:?}"
    );
    let created_id_mapping = create_id_mapping_workflow(&emulator, &id_mapping.request()).await;    assert_eq!(
        created_id_mapping.status, 200,
        "the two kinds are separate namespaces, so this create must succeed, got \
         {created_id_mapping:?}"
    );

    let read_matching = emulator.get_matching_workflow(name).await;
    let read_id_mapping = get_id_mapping_workflow(&emulator, name).await;
    assert_eq!(
        string_member(&read_matching.body, "workflowArn"),
        expected_arn("matchingworkflow", name),
        "the matching workflow must keep its own ARN, got {:?}",
        read_matching.body
    );
    assert_eq!(
        string_member(&read_id_mapping.body, "workflowArn"),
        expected_arn("idmappingworkflow", name),
        "the ID mapping workflow must keep its own ARN, got {:?}",
        read_id_mapping.body
    );
    assert_configuration(
        id_mapping.case,
        "GetIdMappingWorkflow",
        &id_mapping,
        &read_id_mapping.body,
    );
    assert_eq!(
        read_matching.body.get("description").and_then(Value::as_str),
        Some("the matching one"),
        "the matching workflow's own record must be untouched, got {:?}",
        read_matching.body
    );
}

// --- the workflow's runs ---------------------------------------------------------

/// How long one job's lifecycle may take before the test gives up. The emulator's own
/// per-status span is well under 1 s, so this is a generous ceiling that keeps the suite
/// deterministic on a loaded machine rather than a second assertion about timing.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);

/// How often a job is polled while waiting for it to settle.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// `POST /idmappingworkflows/{workflowName}/jobs` — `StartIdMappingJob`'s modelled HTTP
/// binding (`smithy_query(query="operation",operation="StartIdMappingJob")`).
pub(crate) async fn start_id_mapping_job(
    emulator: &Emulator,
    workflow_name: &str,
    body: Option<&Value>,
) -> Reply {
    emulator
        .call(
            "POST",
            &format!("/idmappingworkflows/{workflow_name}/jobs"),
            body,
        )
        .await
}

/// `GET /idmappingworkflows/{workflowName}/jobs/{jobId}` — `GetIdMappingJob`.
pub(crate) async fn get_id_mapping_job(
    emulator: &Emulator,
    workflow_name: &str,
    job_id: &str,
) -> Reply {
    emulator
        .call(
            "GET",
            &format!("/idmappingworkflows/{workflow_name}/jobs/{job_id}"),
            None,
        )
        .await
}

/// `GET /idmappingworkflows/{workflowName}/jobs` — `ListIdMappingJobs`, with the query
/// string a paging caller sends. `pub(crate)` so the sibling message-text suite asks
/// over the SAME request builder.
pub(crate) async fn list_id_mapping_jobs(
    emulator: &Emulator,
    workflow_name: &str,
    query: &str,
) -> Reply {
    emulator
        .call(
            "GET",
            &format!("/idmappingworkflows/{workflow_name}/jobs{query}"),
            None,
        )
        .await
}

/// A `CreateIdMappingWorkflow` request to run jobs against: one `SOURCE` and one
/// `TARGET` input source over Glue tables, mapped on one rule, and an output path.
fn runnable_workflow(name: &str, incremental: bool) -> Value {
    let mut request = json!({
        "workflowName": name,
        "inputSourceConfig": [
            {
                "inputSourceARN": glue_table_arn("customers"),
                "schemaName": "customers",
                "type": "SOURCE",
            },
            {
                "inputSourceARN": glue_table_arn("prospects"),
                "schemaName": "customers",
                "type": "TARGET",
            },
        ],
        "outputSourceConfig": [{ "outputS3Path": "s3://er-output/id-mapping" }],
        "idMappingTechniques": {
            "idMappingType": "RULE_BASED",
            "ruleBasedProperties": {
                "rules": [{ "ruleName": "byname", "matchingKeys": ["name"] }],
                "ruleDefinitionType": "SOURCE",
                "attributeMatchingModel": "ONE_TO_ONE",
                "recordMatchingModel": "MANY_SOURCE_TO_ONE_TARGET",
            },
        },
        "roleArn": role_arn(),
    });
    if incremental {
        request["incrementalRunConfig"] = json!({ "incrementalRunType": "ON_DEMAND" });
    }
    request
}

/// Create the workflow one job row runs against. The schema mapping its input sources
/// name is seeded ONCE per emulator by the caller.
async fn given_runnable_workflow(emulator: &Emulator, name: &str, incremental: bool) {
    let created = create_id_mapping_workflow(emulator, &runnable_workflow(name, incremental)).await;
    assert_eq!(
        created.status, 200,
        "setup: the ID mapping workflow {name} must be created, got {created:?}"
    );
}

/// Poll `GetIdMappingJob` until the job reports a terminal `JobStatus`, and answer that
/// reply.
async fn settle(case: &str, emulator: &Emulator, workflow_name: &str, job_id: &str) -> Reply {
    let started = Instant::now();
    loop {
        let reply = get_id_mapping_job(emulator, workflow_name, job_id).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200 from GetIdMappingJob, got {reply:?}"
        );
        let status = string_member(&reply.body, "status");
        if status == "SUCCEEDED" || status == "FAILED" {
            return reply;
        }
        assert!(
            started.elapsed() < SETTLE_TIMEOUT,
            "case {case:?}: the job never settled; last status {status:?} in {:?}",
            reply.body
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// One row of the start table: how the workflow is configured, what the start asks for,
/// and the `jobType` the job must therefore run with.
struct JobRow {
    case: &'static str,
    workflow_name: &'static str,
    /// Whether the workflow is created with an `incrementalRunConfig`.
    incremental_run_config: bool,
    /// The `jobType` the start names, when it names one.
    job_type: Option<&'static str>,
    /// Whether the start carries an `outputSourceConfig` of its own.
    job_output: bool,
    /// The `jobType` the job must run with.
    expected_job_type: &'static str,
}

/// The start table: the `jobType` rule over every form the model gives it, and the
/// output-source override over absent and present.
///
/// `INCREMENTAL` "is the default value if the CreateIdMappingWorkflow API is configured
/// with an incrementalRunConfig" and `BATCH` "is the default value if the
/// CreateIdMappingWorkflow API isn't configured with an incrementalRunConfig"
/// (`smithy_query(query="operation",operation="StartIdMappingJob")`), and a start that
/// names a type runs with it whatever the workflow's configuration — so every
/// combination of the two is a row. The third value the enum publishes
/// (`smithy_query(query="shape",shape="JobType")`: `BATCH | INCREMENTAL | DELETE_ONLY`)
/// processes something else entirely and has its own test below.
fn job_rows() -> Vec<JobRow> {
    vec![
        JobRow {
            case: "no incrementalRunConfig and no jobType: BATCH is the default",
            workflow_name: "runs-batch-default",
            incremental_run_config: false,
            job_type: None,
            job_output: false,
            expected_job_type: "BATCH",
        },
        JobRow {
            case: "an incrementalRunConfig and no jobType: INCREMENTAL is the default",
            workflow_name: "runs_incremental_default",
            incremental_run_config: true,
            job_type: None,
            job_output: false,
            expected_job_type: "INCREMENTAL",
        },
        JobRow {
            case: "an incrementalRunConfig and a start naming BATCH",
            workflow_name: "runs-batch-asked",
            incremental_run_config: true,
            job_type: Some("BATCH"),
            job_output: false,
            expected_job_type: "BATCH",
        },
        JobRow {
            case: "no incrementalRunConfig and a start naming INCREMENTAL",
            workflow_name: "runs-incremental-asked",
            incremental_run_config: false,
            job_type: Some("INCREMENTAL"),
            job_output: false,
            expected_job_type: "INCREMENTAL",
        },
        JobRow {
            case: "a start naming its own output source",
            workflow_name: "runs-job-output",
            incremental_run_config: false,
            job_type: None,
            job_output: true,
            expected_job_type: "BATCH",
        },
    ]
}

/// The start request one row issues, when it carries a body at all.
fn start_body(row: &JobRow) -> Option<Value> {
    let mut body = Map::new();
    if let Some(job_type) = row.job_type {
        body.insert("jobType".to_string(), json!(job_type));
    }
    if row.job_output {
        body.insert(
            "outputSourceConfig".to_string(),
            json!([{
                "roleArn": role_arn(),
                "outputS3Path": "s3://er-output/this-job",
            }]),
        );
    }
    (!body.is_empty()).then(|| Value::Object(body))
}

#[tokio::test]
async fn an_id_mapping_job_is_persisted_against_its_workflow_and_read_back() {
    let emulator = Emulator::new();
    emulator.seed_schema_mapping("customers").await;

    for row in job_rows() {
        let case = row.case;
        let name = row.workflow_name;
        given_runnable_workflow(&emulator, name, row.incremental_run_config).await;

        let started = start_id_mapping_job(&emulator, name, start_body(&row).as_ref()).await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: expected HTTP 200 from StartIdMappingJob, got {started:?}"
        );
        let job_id = string_member(&started.body, "jobId");
        assert!(
            job_id.len() == 32 && job_id.chars().all(|digit| digit.is_ascii_hexdigit()),
            "case {case:?}: the minted jobId must be 32 lowercase hex characters as the \
             modelled JobId requires, got {job_id:?}"
        );
        assert_eq!(
            string_member(&started.body, "jobType"),
            row.expected_job_type,
            "case {case:?}: expected the started job to run with {:?}, got {:?}",
            row.expected_job_type,
            started.body
        );
        let echoed = started.body.get("outputSourceConfig").cloned();
        assert_eq!(
            echoed.is_some(),
            row.job_output,
            "case {case:?}: only an output source the START carried is echoed, got {:?}",
            started.body
        );

        // The job the start minted is PERSISTED: a read addresses it by
        // (workflowName, jobId) and answers the record, starting in the status a start
        // leaves it in.
        let read = get_id_mapping_job(&emulator, name, &job_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the started job must be readable, got {read:?}"
        );
        assert_eq!(
            (
                string_member(&read.body, "jobId"),
                string_member(&read.body, "status"),
                string_member(&read.body, "jobType"),
                read.body.get("outputSourceConfig").cloned(),
            ),
            (
                job_id.clone(),
                "QUEUED".to_string(),
                row.expected_job_type.to_string(),
                echoed.clone(),
            ),
            "case {case:?}: the reader serves the job the start persisted, got {:?}",
            read.body
        );
        assert!(
            timestamp_member(&read.body, "startTime") > 0.0,
            "case {case:?}: a started job carries the instant it was started, got {:?}",
            read.body
        );
        assert!(
            read.body.get("endTime").is_none() && read.body.get("metrics").is_none(),
            "case {case:?}: a job whose run is not over reports neither an end nor \
             metrics, got {:?}",
            read.body
        );

        // And the workflow LISTS it, reporting the same job the reader does.
        let listed = list_id_mapping_jobs(&emulator, name, "").await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected HTTP 200 from ListIdMappingJobs, got {listed:?}"
        );
        assert_eq!(
            listed.body["jobs"]
                .as_array()
                .map(|jobs| jobs.len())
                .unwrap_or_default(),
            1,
            "case {case:?}: the workflow lists the one run it holds, got {:?}",
            listed.body
        );
        assert_eq!(
            (
                string_member(&listed.body["jobs"][0], "jobId"),
                string_member(&listed.body["jobs"][0], "status"),
            ),
            (job_id.clone(), string_member(&read.body, "status")),
            "case {case:?}: a listing and a read of one job cannot disagree, got {:?}",
            listed.body
        );

        let settled = settle(case, &emulator, name, &job_id).await;
        // This suite catalogues no input table, so there is nothing for the run to read
        // and no success to report for it: the job ends FAILED carrying the reason.
        assert_eq!(
            string_member(&settled.body, "status"),
            "FAILED",
            "case {case:?}: a run that could not read its input must not report a \
             success, got {:?}",
            settled.body
        );
        let reason = settled.body["errorDetails"]["errorMessage"]
            .as_str()
            .unwrap_or_default();
        assert!(
            !reason.is_empty(),
            "case {case:?}: a failed run must say why, got {:?}",
            settled.body
        );
        assert!(
            settled.body.get("metrics").is_none(),
            "case {case:?}: a run that counted nothing reports no metrics, got {:?}",
            settled.body
        );
        assert!(
            timestamp_member(&settled.body, "endTime") > 0.0,
            "case {case:?}: a terminal job carries the instant it ended, got {:?}",
            settled.body
        );

        // A settled job is stable: a second read answers exactly the same body, so
        // reading never changes what a later caller sees.
        let again = get_id_mapping_job(&emulator, name, &job_id).await;
        assert_eq!(
            again.body, settled.body,
            "case {case:?}: two reads of a settled job must be identical"
        );
    }
}

#[tokio::test]
async fn a_delete_only_run_processes_the_deletion_requests_the_workflow_holds() {
    let emulator = Emulator::new();
    emulator.seed_schema_mapping("customers").await;
    let name = "runs-delete-only";
    given_runnable_workflow(&emulator, name, false).await;

    // `DELETE_ONLY` processes "only deletion requests from BatchDeleteUniqueIds", and
    // this service records such a request against a MATCHING workflow, so an ID mapping
    // workflow holds none: the run processes no record, and says so with zeros rather
    // than failing or inventing a count.
    let started = start_id_mapping_job(
        &emulator,
        name,
        Some(&json!({ "jobType": "DELETE_ONLY" })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "case delete only: expected HTTP 200 from StartIdMappingJob, got {started:?}"
    );
    let job_id = string_member(&started.body, "jobId");
    let settled = settle("delete only", &emulator, name, &job_id).await;
    assert_eq!(
        (
            string_member(&settled.body, "status"),
            string_member(&settled.body, "jobType"),
            settled.body["metrics"]["inputRecords"].as_i64(),
            settled.body["metrics"]["deleteRecordsProcessed"].as_i64(),
            settled.body["metrics"]["totalMappedRecords"].as_i64(),
        ),
        (
            "SUCCEEDED".to_string(),
            "DELETE_ONLY".to_string(),
            Some(0),
            Some(0),
            Some(0),
        ),
        "case delete only: a run with no deletion request to process counts none, got \
         {:?}",
        settled.body
    );
}

#[tokio::test]
async fn a_workflow_with_a_job_in_progress_refuses_a_second_id_mapping_start() {
    let emulator = Emulator::new();
    emulator.seed_schema_mapping("customers").await;
    let name = "runs-one-at-a-time";
    given_runnable_workflow(&emulator, name, false).await;

    let first = start_id_mapping_job(&emulator, name, None).await;
    assert_eq!(
        first.status, 200,
        "the first start must succeed, got {first:?}"
    );
    let first_id = string_member(&first.body, "jobId");

    let refused = start_id_mapping_job(&emulator, name, None).await;
    assert_eq!(
        (refused.status, refused.error_code.as_deref()),
        (400, Some("ConflictException")),
        "a second start while a job is in progress must be refused, got {refused:?}"
    );
    assert!(
        refused.body.get("jobId").is_none(),
        "a refused start must mint no job, got {:?}",
        refused.body
    );
    assert_eq!(
        string_member(&refused.body, "message"),
        "IdMappingWorkflow is currently running",
        "the conflict must name the state it refuses for, got {:?}",
        refused.body
    );

    // Once the first job is terminal the slot is free again, and the new job is a
    // DIFFERENT one that the workflow lists beside the first.
    settle("one at a time", &emulator, name, &first_id).await;
    let second = start_id_mapping_job(&emulator, name, None).await;
    assert_eq!(
        second.status, 200,
        "a start after the previous job settled must succeed, got {second:?}"
    );
    let second_id = string_member(&second.body, "jobId");
    assert_ne!(
        second_id, first_id,
        "a new start must mint a new jobId"
    );

    // Both runs are listed, and a page bound is honoured: the token continues at the
    // first job the page did not return.
    let page = list_id_mapping_jobs(&emulator, name, "?maxResults=1").await;
    assert_eq!(
        page.body["jobs"].as_array().map(Vec::len),
        Some(1),
        "a page of one holds one job, got {:?}",
        page.body
    );
    let token = string_member(&page.body, "nextToken");
    assert!(
        !token.is_empty(),
        "a page that did not reach the end must carry a token, got {:?}",
        page.body
    );
    let rest = list_id_mapping_jobs(&emulator, name, &format!("?nextToken={token}")).await;
    let listed: Vec<String> = page.body["jobs"]
        .as_array()
        .into_iter()
        .chain(rest.body["jobs"].as_array())
        .flatten()
        .map(|job| string_member(job, "jobId"))
        .collect();
    assert_eq!(
        listed.iter().collect::<std::collections::BTreeSet<_>>(),
        [&first_id, &second_id]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "paging over the workflow's jobs must reach every run it holds, got {listed:?}"
    );

    // A token this service never issued is refused rather than served as an arbitrary
    // suffix of the collection.
    let invalid = list_id_mapping_jobs(&emulator, name, "?nextToken=not%2Fa%2Btoken").await;
    assert_eq!(
        (invalid.status, invalid.error_code.as_deref()),
        (400, Some("ValidationException")),
        "a token this service never issued must be refused, got {invalid:?}"
    );
}

#[tokio::test]
async fn an_unknown_id_mapping_workflow_or_job_is_refused_with_resource_not_found() {
    let emulator = Emulator::new();
    emulator.seed_schema_mapping("customers").await;
    let name = "runs-not-found";
    given_runnable_workflow(&emulator, name, false).await;

    // A workflow that was never created: this operation's own doc says the workflow
    // "must have previously been created using the CreateIdMappingWorkflow endpoint",
    // so the start is refused and mints nothing.
    for absent in [
        "never-created",
        // The label also admits the workflow's ARN, and an ARN naming no workflow of
        // this account names nothing.
        &expected_arn("idmappingworkflow", "never-created").replace('/', "%2F"),
    ] {
        let refused = start_id_mapping_job(&emulator, absent, None).await;
        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (404, Some("ResourceNotFoundException")),
            "case {absent:?}: expected 404 ResourceNotFoundException, got {refused:?}"
        );
        assert_eq!(
            string_member(&refused.body, "message"),
            "Workflow not found.",
            "case {absent:?}: the start's own refusal text, got {:?}",
            refused.body
        );
        assert!(
            refused.body.get("jobId").is_none(),
            "case {absent:?}: a refused start must mint no job, got {:?}",
            refused.body
        );
        assert_eq!(
            list_id_mapping_jobs(&emulator, absent, "").await.status,
            404,
            "case {absent:?}: the jobs of a workflow that does not exist cannot be listed"
        );
    }

    let started = start_id_mapping_job(&emulator, name, None).await;
    let job_id = string_member(&started.body, "jobId");

    // A job id of the modelled form that the workflow does not hold is the missing JOB;
    // a workflow that does not exist is the missing WORKFLOW, whichever job is asked
    // for.
    let unknown_job = get_id_mapping_job(&emulator, name, &"0".repeat(32)).await;
    assert_eq!(
        (
            unknown_job.status,
            unknown_job.error_code.as_deref(),
            string_member(&unknown_job.body, "message"),
        ),
        (
            404,
            Some("ResourceNotFoundException"),
            "IdMappingJob Not Found".to_string(),
        ),
        "an unknown job id must read as the missing job, got {unknown_job:?}"
    );
    let unknown_workflow = get_id_mapping_job(&emulator, "never-created", &job_id).await;
    assert_eq!(
        (
            unknown_workflow.status,
            string_member(&unknown_workflow.body, "message"),
        ),
        (404, "IdMappingWorkflow Not Found".to_string()),
        "an unknown workflow must read as the missing workflow, got {unknown_workflow:?}"
    );

    // The ARN form of the label addresses the SAME job as the name.
    let by_arn = get_id_mapping_job(
        &emulator,
        &expected_arn("idmappingworkflow", name).replace('/', "%2F"),
        &job_id,
    )
    .await;
    assert_eq!(
        (by_arn.status, string_member(&by_arn.body, "jobId")),
        (200, job_id.clone()),
        "either form of the label addresses the same job, got {by_arn:?}"
    );

    // A job belongs to the workflow it runs: deleting the workflow takes its runs with
    // it, so nothing of them survives for a workflow later created under the same name.
    settle("not found", &emulator, name, &job_id).await;
    let deleted = emulator
        .call("DELETE", &format!("/idmappingworkflows/{name}"), None)
        .await;
    assert_eq!(
        deleted.status, 200,
        "the delete must succeed, got {deleted:?}"
    );
    given_runnable_workflow(&emulator, name, false).await;
    let orphan = get_id_mapping_job(&emulator, name, &job_id).await;
    assert_eq!(
        (orphan.status, string_member(&orphan.body, "message")),
        (404, "IdMappingJob Not Found".to_string()),
        "a workflow recreated under the same name must inherit no run, got {orphan:?}"
    );
    assert_eq!(
        list_id_mapping_jobs(&emulator, name, "").await.body["jobs"]
            .as_array()
            .map(Vec::len),
        Some(0),
        "a recreated workflow holds no run at all"
    );
}
