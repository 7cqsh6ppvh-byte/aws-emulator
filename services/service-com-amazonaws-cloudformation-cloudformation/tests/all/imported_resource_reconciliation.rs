// SPDX-License-Identifier: CC0-1.0

//! What executing an IMPORT change set leaves the resource it adopts in, and which mappings
//! CloudFormation will plan one from at all — end to end over the awsQuery wire, with each
//! adopted resource read back through its OWNING service's own wire.
//!
//! RULE: executing an IMPORT change set RECONCILES every resource it adopts to the template
//! that adopts it. The configuration the resource is REALLY in is what the deployment compares
//! the declarations against, so each declared property whose live value differs is applied
//! through the owning service's own update — and a resource already in the configuration its
//! declaration states has nothing asked of its service at all.
//!
//! RULE: a `ResourcesToImport` entry identifies the resource it adopts by the keys its resource
//! TYPE is identified by — "the key is the name of one of the primary identifiers for the
//! resource (for example, BucketName for AWS::S3::Bucket resources)" — and a mapping keyed by
//! any other property is refused HTTP 400 `ValidationError` before the change set, or the stack
//! it would be planned for, exists.
//!
//! The rows differ along what each rule generalises over: which property the live resource
//! disagrees with its declaration about, how many properties it disagrees about, whether it
//! disagrees at all, which service owns the adopted resource, and which key a mapping supplies
//! for which type.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::{create_change_set, execute_change_set, settle_the_store};
use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::dynamic_references::{put_parameter, ssm};
use crate::harness::{call, member, settled_stack_status, xml_blocks, xml_text, REGION};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// A router carrying CloudFormation, Amazon SQS and Systems Manager on ONE engine — the shape
/// `core/router/src/lib.rs` mounts every service in — plus the engine behind it, so a case can
/// make the transitions the store owes due.
///
/// Its own router rather than the shared harness's, for the reason
/// `redeployed_queue_keeps_its_reported_url.rs` records: mounting Amazon SQS for every suite of
/// this target would change what the accounts those suites build hold.
///
/// `pub(crate)` because `migrated_stack_template_reads.rs` drives the same three services.
pub(crate) fn router_with_the_owning_services() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>)
{
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// Create the queue a row ADOPTS, with the attributes it really carries, and answer the url
/// Amazon SQS reports it at.
async fn live_queue(router: &MultiServiceRouter, case: &str, name: &str, live: &Value) -> String {
    let (code, answered) = sqs(
        router,
        "CreateQueue",
        &json!({ "QueueName": name, "Attributes": live }),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateQueue({name}) must answer 200, got {code} with {answered}"
    );
    answered
        .get("QueueUrl")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue must report a url, got {answered}"))
        .to_string()
}

/// The value Amazon SQS reports for one attribute of the queue `url` addresses.
async fn queue_attribute(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    attribute: &str,
) -> Option<String> {
    let (code, answered) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["All"] }),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueAttributes({url}) must answer 200, got {code} with {answered}"
    );
    answered
        .pointer(&format!("/Attributes/{attribute}"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Every `(ResourceStatus)` one logical id's events report, in the order the stack recorded
/// them: what the execution DID about that resource.
async fn resource_statuses(
    router: &MultiServiceRouter,
    stack: &str,
    logical_id: &str,
) -> Vec<String> {
    let (_, body) = call(
        router,
        "DescribeStackEvents",
        &[member("StackName", stack)],
    )
    .await;
    xml_blocks(&body, "member")
        .into_iter()
        .filter(|event| xml_text(event, "LogicalResourceId").as_deref() == Some(logical_id))
        .filter_map(|event| xml_text(&event, "ResourceStatus"))
        .collect()
}

/// The `ResourcesToImport` members one mapping is sent as.
fn mapping(resource_type: &str, logical_id: &str, keys: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut members = vec![
        member("ResourcesToImport.member.1.ResourceType", resource_type),
        member("ResourcesToImport.member.1.LogicalResourceId", logical_id),
    ];
    for (position, (key, value)) in keys.iter().enumerate() {
        let entry = position + 1;
        members.push(member(
            &format!("ResourcesToImport.member.1.ResourceIdentifier.entry.{entry}.key"),
            key,
        ));
        members.push(member(
            &format!("ResourcesToImport.member.1.ResourceIdentifier.entry.{entry}.value"),
            value,
        ));
    }
    members
}

/// One queue row: the attributes the live queue carries, the ones its declaration states, and
/// the values Amazon SQS must report once the import has been executed.
struct QueueRow {
    case: &'static str,
    stack: &'static str,
    queue: &'static str,
    /// The attribute map the queue is really created with.
    live: &'static [(&'static str, &'static str)],
    /// The properties the importing template declares for it.
    declared: &'static [(&'static str, &'static str)],
    /// What the queue must carry afterwards, attribute by attribute.
    reconciled: &'static [(&'static str, &'static str)],
    /// The attributes the live queue carries that its declaration states NOWHERE, each with
    /// the value it must still carry: an import applies the template, so a property the
    /// template does not address is left exactly as the adopted resource had it.
    untouched: &'static [(&'static str, &'static str)],
}

/// The rows span what the rule generalises over: one property out of step, several at once, a
/// property the live queue already agrees about beside one it does not, a declaration the live
/// queue already satisfies whole, and — in every row — the properties the template addresses
/// nowhere.
const QUEUE_ROWS: &[QueueRow] = &[
    QueueRow {
        case: "one property the live queue disagrees with",
        stack: "import-reconcile-one",
        queue: "import-reconcile-one-queue",
        live: &[("VisibilityTimeout", "30"), ("MessageRetentionPeriod", "86400")],
        declared: &[("VisibilityTimeout", "90")],
        reconciled: &[("VisibilityTimeout", "90")],
        untouched: &[("MessageRetentionPeriod", "86400")],
    },
    QueueRow {
        case: "several properties out of step at once",
        stack: "import-reconcile-many",
        queue: "import-reconcile-many-queue",
        live: &[
            ("VisibilityTimeout", "30"),
            ("MessageRetentionPeriod", "345600"),
            ("DelaySeconds", "0"),
        ],
        declared: &[
            ("VisibilityTimeout", "120"),
            ("MessageRetentionPeriod", "86400"),
            ("DelaySeconds", "15"),
        ],
        reconciled: &[
            ("VisibilityTimeout", "120"),
            ("MessageRetentionPeriod", "86400"),
            ("DelaySeconds", "15"),
        ],
        untouched: &[],
    },
    QueueRow {
        case: "one property out of step and one the live queue already carries",
        stack: "import-reconcile-part",
        queue: "import-reconcile-part-queue",
        live: &[("VisibilityTimeout", "45"), ("DelaySeconds", "5")],
        declared: &[("VisibilityTimeout", "45"), ("DelaySeconds", "20")],
        reconciled: &[("VisibilityTimeout", "45"), ("DelaySeconds", "20")],
        untouched: &[],
    },
    QueueRow {
        case: "a declaration the live queue already agrees with",
        stack: "import-reconcile-agreed",
        queue: "import-reconcile-agreed-queue",
        live: &[("VisibilityTimeout", "60"), ("DelaySeconds", "5")],
        declared: &[("VisibilityTimeout", "60")],
        reconciled: &[("VisibilityTimeout", "60")],
        untouched: &[("DelaySeconds", "5")],
    },
];

/// The template one queue row imports with: the queue under the name it already has, carrying
/// the `DeletionPolicy` CloudFormation requires of every imported resource and the properties
/// the row declares.
fn queue_template(queue: &str, declared: &[(&str, &str)]) -> String {
    let mut properties = json!({ "QueueName": queue });
    for (property, value) in declared {
        // Declared as the NUMBER a template states an interval as, which is the side of the
        // comparison the owning service carries as the text of an attribute.
        let value: Value = value
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::from(*value));
        properties[*property] = value;
    }
    json!({
        "Resources": {
            "Queue": {
                "Type": "AWS::SQS::Queue",
                "DeletionPolicy": "Retain",
                "Properties": properties,
            },
        },
    })
    .to_string()
}

#[tokio::test]
async fn an_executed_import_reconciles_the_adopted_queue_to_its_template() {
    for row in QUEUE_ROWS {
        let case = row.case;
        let (router, engine) = router_with_the_owning_services();
        let live: Value = row
            .live
            .iter()
            .map(|(attribute, value)| ((*attribute).to_string(), Value::from(*value)))
            .collect::<serde_json::Map<String, Value>>()
            .into();
        let url = live_queue(&router, case, row.queue, &live).await;

        let (code, body) = create_change_set(
            &router,
            row.stack,
            "cs",
            &[
                vec![
                    member("ChangeSetType", "IMPORT"),
                    member("TemplateBody", &queue_template(row.queue, row.declared)),
                ],
                mapping("AWS::SQS::Queue", "Queue", &[("QueueUrl", &url)]),
            ]
            .concat(),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the import must be planned, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let (code, body) = execute_change_set(&router, "cs", Some(row.stack)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the import must be executable, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let reached = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            reached, status::IMPORT_COMPLETE,
            "case {case:?}: expected the import to complete, got {reached}"
        );

        // The queue Amazon SQS holds is the one the template declares: every property the
        // template states, the live queue now carries.
        for (attribute, expected) in row.reconciled {
            let reported = queue_attribute(&router, case, &url, attribute).await;
            assert_eq!(
                reported.as_deref(),
                Some(*expected),
                "case {case:?}: expected the imported queue's {attribute} to read {expected:?}, \
                 got {reported:?}"
            );
        }

        // ...and only what the template addresses: a property the declaration states nowhere
        // is left exactly as the adopted queue carried it, never reset to an attribute's
        // default by a resource the stack did not create.
        for (attribute, expected) in row.untouched {
            let reported = queue_attribute(&router, case, &url, attribute).await;
            assert_eq!(
                reported.as_deref(),
                Some(*expected),
                "case {case:?}: expected the undeclared {attribute} to stay {expected:?}, got \
                 {reported:?}"
            );
        }

        // ...and the stack reports the resource it brought under management as the resource it
        // adopted rather than one it created.
        let statuses = resource_statuses(&router, row.stack, "Queue").await;
        assert!(
            statuses.iter().all(|status| status != "CREATE_IN_PROGRESS"),
            "case {case:?}: expected the queue to be adopted rather than created, got the \
             events {statuses:?}"
        );
    }
}

/// RULE (the same one, over ANOTHER owning service): an import reconciles the resource it
/// adopts whatever type it is — a Systems Manager parameter whose live value differs from the
/// one its declaration states carries the declared value once the import has been executed.
#[tokio::test]
async fn an_executed_import_reconciles_an_adopted_parameter_to_its_template() {
    // `(case, the parameter, the value it really carries, the value its declaration states)`.
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a parameter whose value the template states differently",
            "/import/reconcile/value",
            "live",
            "declared",
        ),
        (
            "a parameter whose value the template already states",
            "/import/reconcile/agreed",
            "held",
            "held",
        ),
    ];
    for (case, name, live, declared) in rows {
        let (router, engine) = router_with_the_owning_services();
        put_parameter(&router, case, name, "String", live).await;
        let stack = format!("import-reconcile{}", name.replace('/', "-"));
        let template = json!({
            "Resources": {
                "Param": {
                    "Type": "AWS::SSM::Parameter",
                    "DeletionPolicy": "Retain",
                    "Properties": { "Name": name, "Type": "String", "Value": declared },
                },
            },
        })
        .to_string();
        let (code, body) = create_change_set(
            &router,
            &stack,
            "cs",
            &[
                vec![
                    member("ChangeSetType", "IMPORT"),
                    member("TemplateBody", &template),
                ],
                mapping("AWS::SSM::Parameter", "Param", &[("Name", name)]),
            ]
            .concat(),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the import must be planned, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let (code, body) = execute_change_set(&router, "cs", Some(&stack)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the import must be executable, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let reached = settled_stack_status(case, &router, REGION, &stack).await;
        assert_eq!(
            reached, status::IMPORT_COMPLETE,
            "case {case:?}: expected the import to complete, got {reached}"
        );

        let (code, held) = ssm(&router, "GetParameter", &json!({"Name": name})).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the imported parameter must still be there, got {code} {held}"
        );
        let reported = held
            .pointer("/Parameter/Value")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        assert_eq!(
            reported.as_deref(),
            Some(*declared),
            "case {case:?}: expected the imported parameter to carry {declared:?}, got \
             {reported:?}"
        );
    }
}

/// One mapping row: the type it names, the keys it supplies, and whether CloudFormation will
/// plan a change set from it.
struct MappingRow {
    case: &'static str,
    stack: &'static str,
    resource_type: &'static str,
    /// What the declaration states, inside its `Properties`.
    properties: &'static str,
    /// The `ResourceIdentifier` entries the mapping carries.
    keys: &'static [(&'static str, &'static str)],
    /// The refusal, or `None` for a mapping the type's own identifiers admit.
    refusal: Option<&'static str>,
}

/// The rows span the identifier catalogue: a type identified by a published return value, one
/// identified by its own name property, one whose identifier property is spelled unlike the
/// type, and — on the refusing side — a key that names another property of the type, a key the
/// type does not declare at all, and one part of a COMPOSITE identifier supplied alone.
///
/// Source for each expected identifier: the type's own resource provider schema
/// (`primaryIdentifier`), which is what the CloudFormation User Guide's "Resources that support
/// import operations" table publishes as the identifier an import of one takes, and what
/// `GetTemplateSummary` reports as `ResourceIdentifierSummary$ResourceIdentifiers`.
const MAPPING_ROWS: &[MappingRow] = &[
    MappingRow {
        case: "a queue keyed by the url its Ref returns",
        stack: "import-key-queue-url",
        resource_type: "AWS::SQS::Queue",
        properties: r#""QueueName":"import-key-queue""#,
        keys: &[("QueueUrl", "https://sqs.us-east-1.amazonaws.com/000000000000/import-key-queue")],
        refusal: None,
    },
    MappingRow {
        case: "a queue keyed by its name, which is not its primary identifier",
        stack: "import-key-queue-name",
        resource_type: "AWS::SQS::Queue",
        properties: r#""QueueName":"import-key-queue""#,
        keys: &[("QueueName", "import-key-queue")],
        refusal: Some(
            "Invalid resource identifier for resource type AWS::SQS::Queue. Expected [QueueUrl]",
        ),
    },
    MappingRow {
        case: "a parameter keyed by the Name its own API takes",
        stack: "import-key-parameter",
        resource_type: "AWS::SSM::Parameter",
        properties: r#""Name":"/import/key","Type":"String","Value":"held""#,
        keys: &[("Name", "/import/key")],
        refusal: None,
    },
    MappingRow {
        case: "a parameter keyed by a property the type does not declare",
        stack: "import-key-parameter-wrong",
        resource_type: "AWS::SSM::Parameter",
        properties: r#""Name":"/import/key","Type":"String","Value":"held""#,
        keys: &[("ParameterName", "/import/key")],
        refusal: Some(
            "Invalid resource identifier for resource type AWS::SSM::Parameter. Expected [Name]",
        ),
    },
    MappingRow {
        case: "a bucket keyed by its BucketName",
        stack: "import-key-bucket",
        resource_type: "AWS::S3::Bucket",
        properties: r#""BucketName":"import-key-bucket""#,
        keys: &[("BucketName", "import-key-bucket")],
        refusal: None,
    },
    MappingRow {
        case: "a bucket keyed by its ARN",
        stack: "import-key-bucket-arn",
        resource_type: "AWS::S3::Bucket",
        properties: r#""BucketName":"import-key-bucket""#,
        keys: &[("Arn", "arn:aws:s3:::import-key-bucket")],
        refusal: Some(
            "Invalid resource identifier for resource type AWS::S3::Bucket. Expected \
             [BucketName]",
        ),
    },
    MappingRow {
        case: "a table keyed by one part of its composite identifier alone",
        stack: "import-key-glue-table",
        resource_type: "AWS::Glue::Table",
        properties: r#""DatabaseName":"ledger","TableInput":{"Name":"orders"}"#,
        keys: &[("Name", "orders")],
        refusal: Some(
            "Invalid resource identifier for resource type AWS::Glue::Table. Expected \
             [CatalogId, DatabaseName, Name]",
        ),
    },
];

#[tokio::test]
async fn an_import_mapping_is_keyed_by_the_types_own_identifiers() {
    for row in MAPPING_ROWS {
        let case = row.case;
        let (router, _engine) = router_with_the_owning_services();
        let template = format!(
            r#"{{"Resources":{{"Imported":{{"Type":"{}","DeletionPolicy":"Retain",
                "Properties":{{{}}}}}}}}}"#,
            row.resource_type, row.properties
        );
        let (code, body) = create_change_set(
            &router,
            row.stack,
            "cs",
            &[
                vec![
                    member("ChangeSetType", "IMPORT"),
                    member("TemplateBody", &template),
                ],
                mapping(row.resource_type, "Imported", row.keys),
            ]
            .concat(),
        )
        .await;
        match row.refusal {
            None => assert_eq!(
                code, 200,
                "case {case:?}: the mapping names the type's own identifier, so the change set \
                 must be planned, got {code} {body}"
            ),
            Some(refusal) => {
                assert_eq!(
                    (code, xml_text(&body, "Code").unwrap_or_default()),
                    (400, "ValidationError".to_string()),
                    "case {case:?}: expected a 400 ValidationError, got {code} {body}"
                );
                assert_eq!(
                    xml_text(&body, "Message").unwrap_or_default(),
                    refusal,
                    "case {case:?}: expected the refusal to name the mapping and the keys the \
                     type is identified by, got {body}"
                );
                // ...and the refusal came BEFORE anything was written: neither the change set
                // nor the stack it would have been planned for exists.
                let (code, body) = call(
                    &router,
                    "DescribeStacks",
                    &[member("StackName", row.stack)],
                )
                .await;
                assert_eq!(
                    code, 400,
                    "case {case:?}: the refused import must have created no stack, got {code} \
                     {body}"
                );
            }
        }
    }
}
