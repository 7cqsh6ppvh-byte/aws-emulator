// SPDX-License-Identifier: CC0-1.0

//! A deployment strategy whose `ReplicateTo` asks for it is MIRRORED by a Systems Manager
//! document: the create writes it, the delete removes it, and the document name is one
//! namespace both services take names out of.
//!
//! The rule under test: `ReplicateTo` is "save the deployment strategy to a Systems Manager
//! (SSM) document" (`smithy_query(query="operation",operation="CreateDeploymentStrategy")`
//! for `ReplicateTo`), so a strategy created with `SSM_DOCUMENT` exists as a document of
//! the Systems Manager type reserved for AppConfig (`DeploymentStrategy`, one value of that
//! service's `DocumentType` enum) named after the strategy, whose body declares schema
//! version `1.0` and the strategy's rollout criteria
//! (`deploymentDurationInMinutes`, `growthType`, `growthFactor`,
//! `finalBakeTimeInMinutes`); the create is REFUSED, storing no strategy and relaying that
//! service's own failure, when it already holds the name; and deleting the strategy deletes
//! the document, freeing the name. A strategy that replicates nowhere — `NONE`, and the
//! request that names no `ReplicateTo` at all — has no document at all.
//!
//! The mirror is asserted where a client reads it: through Systems Manager's own
//! `DescribeDocument`, `GetDocument` and `ListDocuments`, so a document AppConfig only
//! claimed to have written cannot pass. Both services are mounted on one engine for that
//! reason.
//!
//! The rows below differ along what the rule generalises over: the growth type and growth
//! factor, the rollout and bake windows at both published bounds, whether the strategy
//! carries a description, how the name came to be taken (by a document a client created and
//! by a document an earlier replicated strategy created), and which `ReplicateTo` the
//! request names.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The `ReplicateTo` value that asks for the document, and the Systems Manager
/// `DocumentType` such a strategy is saved as — the two values this suite is about, taken
/// from the service itself so the suite and the handler cannot disagree about them.
use service_com_amazonaws_appconfig_amazonappconfig::state::strategy_documents::{
    REPLICATE_TO_SSM_DOCUMENT, STRATEGY_DOCUMENT_TYPE,
};

use crate::appconfig_workflow::{json_call, Answer};

/// The Region every request below is signed for: the Region the strategy is created in is
/// the Region its document lives in.
const REGION: &str = "us-east-1";

/// `ListDeploymentStrategies` over one page large enough for every strategy a case holds.
async fn list_strategies(router: &MultiServiceRouter) -> Answer {
    json_call(
        router,
        "GET",
        "/deploymentstrategies?max_results=50",
        &Value::Null,
    )
    .await
}

/// AppConfig and Systems Manager on ONE engine: the mirror a strategy is replicated to is
/// Systems Manager's resource, and it is read there.
///
/// `pub(crate)` because the suite that asserts how a refusal of the document hop is RELAYED
/// drives the same two services.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_appconfig_amazonappconfig::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// One `awsJson1_1` RPC against the Systems Manager emulator; the credential scope is what
/// routes it. Answers `(status, body)`.
pub(crate) async fn ssm(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let credential = format!(
        "AKIDTESTTESTTEST/20260101/{REGION}/ssm/aws4_request, SignedHeaders=host, Signature=0000"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ssm.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonSSM.{operation}"))
        .header(
            "authorization",
            format!("AWS4-HMAC-SHA256 Credential={credential}"),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    if payload.is_empty() {
        return (status, Value::Null);
    }
    let parsed = serde_json::from_slice(&payload).unwrap_or_else(|error| {
        panic!(
            "{operation}: Systems Manager answered a body that is not JSON ({error}): {}",
            String::from_utf8_lossy(&payload)
        )
    });
    (status, parsed)
}

/// `POST /deploymentstrategies` with `body`.
pub(crate) async fn create_strategy(router: &MultiServiceRouter, body: &Value) -> Answer {
    json_call(router, "POST", "/deploymentstrategies", body).await
}

/// `DELETE /deployementstrategies/{id}` — AppConfig's own misspelling of the collection,
/// which is the URI the model binds the delete to.
async fn delete_strategy(router: &MultiServiceRouter, id: &str) -> Answer {
    json_call(
        router,
        "DELETE",
        &format!("/deployementstrategies/{id}"),
        &Value::Null,
    )
    .await
}

/// `GET /deploymentstrategies/{id}`.
async fn get_strategy(router: &MultiServiceRouter, id: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("/deploymentstrategies/{id}"),
        &Value::Null,
    )
    .await
}

/// Whether Systems Manager holds a document of this name, through the read a client asks
/// with: `DescribeDocument`.
async fn described(router: &MultiServiceRouter, name: &str) -> Option<Value> {
    let (status, answer) = ssm(router, "DescribeDocument", &json!({ "Name": name })).await;
    if status == 200 {
        return Some(answer["Document"].clone());
    }
    None
}

/// The `Content` Systems Manager serves for the document `name`, parsed as the JSON object
/// a mirror's body is.
async fn document_content(case: &str, router: &MultiServiceRouter, name: &str) -> Value {
    let (status, answer) = ssm(router, "GetDocument", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetDocument {name} expected 200, got {status} / {answer}"
    );
    let content = answer["Content"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetDocument reports no Content: {answer}"));
    serde_json::from_str(content).unwrap_or_else(|error| {
        panic!("case {case:?}: the mirror's body must be JSON ({error}): {content:?}")
    })
}

/// Whether `ListDocuments` reports a document of this name, which is the other read a
/// client discovers the mirror by. Asked with the `Name` filter, the one the listing
/// narrows by a name prefix (`DocumentKeyValuesFilter`'s `Name` key), so the answer is
/// about this document rather than about where it falls in the catalogue's pages.
async fn listed(router: &MultiServiceRouter, name: &str) -> bool {
    let (status, answer) = ssm(
        router,
        "ListDocuments",
        &json!({
            "Filters": [{ "Key": "Name", "Values": [name] }],
            "MaxResults": 50,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListDocuments expected 200, got {status} / {answer}"
    );
    answer["DocumentIdentifiers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|item| item["Name"].as_str() == Some(name))
}

/// A command document a CLIENT creates, to take a document name before AppConfig asks for
/// it. Schema 2.2 with the `mainSteps` such a body has to declare.
pub(crate) fn command_document_body(name: &str) -> Value {
    json!({
        "Name": name,
        "DocumentType": "Command",
        "Content": r#"{"schemaVersion": "2.2", "description": "a client's own document",
            "mainSteps": [{"action": "aws:runShellScript", "name": "run",
            "inputs": {"runCommand": ["echo hello"]}}]}"#,
    })
}

/// One strategy a row asks for, as the request body and the criteria the mirror must carry.
struct Row {
    /// What the case is called in every assertion it makes.
    case: &'static str,
    /// The `CreateDeploymentStrategy` body, minus the `Name` each test mints for it.
    request: Value,
}

/// The rows the mirror is asserted over: the growth types the enum declares, the growth
/// factor at both published bounds of its `1..100` range and in between, the rollout and
/// bake windows at both bounds of their `0..1440` range, and a description present and
/// absent.
///
/// The ranges are the ones the model declares on
/// `CreateDeploymentStrategyRequest$GrowthFactor`, `$DeploymentDurationInMinutes` and
/// `$FinalBakeTimeInMinutes` (`smithy_query(query="operation",
/// operation="CreateDeploymentStrategy")`).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "linear at the lowest growth factor, no window, no description",
            request: json!({
                "DeploymentDurationInMinutes": 0,
                "FinalBakeTimeInMinutes": 0,
                "GrowthFactor": 1,
                "GrowthType": "LINEAR",
                "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
            }),
        },
        Row {
            case: "exponential over the longest rollout and bake windows",
            request: json!({
                "DeploymentDurationInMinutes": 1440,
                "FinalBakeTimeInMinutes": 1440,
                "GrowthFactor": 10,
                "GrowthType": "EXPONENTIAL",
                "Description": "the slowest rollout this service takes",
                "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
            }),
        },
        Row {
            case: "the whole fleet in one interval, with a description",
            request: json!({
                "DeploymentDurationInMinutes": 15,
                "FinalBakeTimeInMinutes": 30,
                "GrowthFactor": 100,
                "GrowthType": "LINEAR",
                "Description": "all at once",
                "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
            }),
        },
        Row {
            case: "no growth type named, which paces the rollout linearly",
            request: json!({
                "DeploymentDurationInMinutes": 6,
                "FinalBakeTimeInMinutes": 1,
                "GrowthFactor": 25,
                "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
            }),
        },
    ]
}

/// The strategy member `member` as the AppConfig response reports it, for comparing the
/// mirror's body against it.
fn reported(case: &str, strategy: &Value, member: &str) -> Value {
    assert!(
        strategy.get(member).is_some(),
        "case {case:?}: CreateDeploymentStrategy must report {member}, got {strategy}"
    );
    strategy[member].clone()
}

/// RULE: a strategy created with `ReplicateTo` `SSM_DOCUMENT` is saved as a Systems Manager
/// document named after the strategy, of the document type reserved for AppConfig, whose
/// body carries the strategy's own rollout criteria.
#[tokio::test]
async fn a_replicated_strategy_is_mirrored_by_a_document_named_after_it() {
    let router = emulator();
    for (index, row) in rows().into_iter().enumerate() {
        let name = format!("mirrored-strategy-{index}");
        let mut body = row.request.clone();
        body["Name"] = Value::from(name.clone());
        let created = create_strategy(&router, &body).await;
        assert_eq!(
            created.status,
            201,
            "case {:?}: CreateDeploymentStrategy expected 201, got {} / {}",
            row.case,
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        let strategy = created.json();

        let Some(document) = described(&router, &name).await else {
            panic!(
                "case {:?}: no Systems Manager document named {name:?} appeared for the \
                 strategy {strategy}",
                row.case
            );
        };
        assert_eq!(
            document["Name"].as_str(),
            Some(name.as_str()),
            "case {:?}: the document must be named after the strategy, got {document}",
            row.case
        );
        assert_eq!(
            document["DocumentType"].as_str(),
            Some(STRATEGY_DOCUMENT_TYPE),
            "case {:?}: expected DocumentType {STRATEGY_DOCUMENT_TYPE}, got {document}",
            row.case
        );
        assert!(
            listed(&router, &name).await,
            "case {:?}: ListDocuments must report the mirror {name:?}",
            row.case
        );

        // The body mirrors the STRATEGY: every rollout criterion AppConfig reports for it is
        // in the document's body, under the lower-camel-case name the body carries it by,
        // beside the schema version such a body declares. The pairing below is
        // (body member, the strategy member it mirrors).
        let content = document_content(row.case, &router, &name).await;
        assert_eq!(
            content["schemaVersion"].as_str(),
            Some("1.0"),
            "case {:?}: the body must declare the schema version of a replicated strategy, \
             got {content}",
            row.case
        );
        for (member, mirrored) in [
            ("deploymentDurationInMinutes", "DeploymentDurationInMinutes"),
            ("growthType", "GrowthType"),
            ("growthFactor", "GrowthFactor"),
            ("finalBakeTimeInMinutes", "FinalBakeTimeInMinutes"),
        ] {
            let expected = reported(row.case, &strategy, mirrored);
            let actual = content[member].clone();
            assert_eq!(
                actual.to_string(),
                expected.to_string(),
                "case {:?}: the mirror's {member} must be the strategy's {mirrored}, \
                 expected {expected}, got {actual} in {content}",
                row.case
            );
        }
        // The document's own name is the strategy's, so the body states no name and no id of
        // its own, and no replication of a document that IS the replica.
        for absent in ["Id", "Name", "name", "replicateTo", "ReplicateTo"] {
            assert!(
                content.get(absent).is_none(),
                "case {:?}: the body must not carry {absent}, got {content}",
                row.case
            );
        }
        match row.request.get("Description") {
            Some(description) => assert_eq!(
                content["description"],
                *description,
                "case {:?}: the mirror must carry the strategy's description, got {content}",
                row.case
            ),
            None => assert!(
                content.get("description").is_none(),
                "case {:?}: a strategy with no description has none in its mirror, got \
                 {content}",
                row.case
            ),
        }
    }
}

/// RULE: deleting a replicated strategy deletes the document it was saved to, which frees
/// the name for whoever asks for it next.
#[tokio::test]
async fn deleting_a_replicated_strategy_deletes_its_document() {
    let router = emulator();
    for (index, row) in rows().into_iter().enumerate() {
        let name = format!("deleted-mirror-{index}");
        let mut body = row.request.clone();
        body["Name"] = Value::from(name.clone());
        let created = create_strategy(&router, &body).await;
        assert_eq!(
            created.status,
            201,
            "case {:?}: CreateDeploymentStrategy expected 201, got {} / {}",
            row.case,
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        let id = created
            .string("Id")
            .unwrap_or_else(|| panic!("case {:?}: the create reports no Id", row.case));
        assert!(
            described(&router, &name).await.is_some(),
            "case {:?}: the mirror must exist before the delete",
            row.case
        );

        let deleted = delete_strategy(&router, &id).await;
        assert_eq!(
            deleted.status,
            204,
            "case {:?}: DeleteDeploymentStrategy expected 204, got {} / {}",
            row.case,
            deleted.status,
            String::from_utf8_lossy(&deleted.body)
        );
        assert!(
            described(&router, &name).await.is_none(),
            "case {:?}: the document {name:?} must be gone with the strategy",
            row.case
        );
        assert!(
            !listed(&router, &name).await,
            "case {:?}: ListDocuments must no longer report {name:?}",
            row.case
        );

        // The NAME is free again: another strategy may take it, which is the observable
        // consequence of the document having gone rather than merely being hidden.
        let again = create_strategy(&router, &body).await;
        assert_eq!(
            again.status,
            201,
            "case {:?}: the freed name must be creatable again, got {} / {}",
            row.case,
            again.status,
            String::from_utf8_lossy(&again.body)
        );
    }
}

/// RULE: a strategy that replicates nowhere has no document — the request that names
/// `NONE` and the one that names no `ReplicateTo` at all.
#[tokio::test]
async fn a_strategy_replicating_nowhere_writes_no_document() {
    let router = emulator();
    let cases: [(&str, Option<&str>); 2] = [("explicitly NONE", Some("NONE")), ("omitted", None)];
    for (case, replicate_to) in cases {
        let name = format!("unreplicated-{}", case.replace(' ', "-"));
        let mut body = json!({
            "Name": name.clone(),
            "DeploymentDurationInMinutes": 10,
            "FinalBakeTimeInMinutes": 5,
            "GrowthFactor": 50,
            "GrowthType": "LINEAR",
        });
        if let Some(replicate_to) = replicate_to {
            body["ReplicateTo"] = Value::from(replicate_to);
        }
        let created = create_strategy(&router, &body).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: CreateDeploymentStrategy expected 201, got {} / {}",
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        assert_eq!(
            created.string("ReplicateTo").as_deref(),
            Some("NONE"),
            "case {case:?}: expected ReplicateTo NONE, got {}",
            created.json()
        );
        assert!(
            described(&router, &name).await.is_none(),
            "case {case:?}: a strategy replicating nowhere must leave no document {name:?}"
        );

        // And its delete, which has no document to remove, still removes the strategy.
        let id = created
            .string("Id")
            .unwrap_or_else(|| panic!("case {case:?}: the create reports no Id"));
        let deleted = delete_strategy(&router, &id).await;
        assert_eq!(
            deleted.status,
            204,
            "case {case:?}: DeleteDeploymentStrategy expected 204, got {} / {}",
            deleted.status,
            String::from_utf8_lossy(&deleted.body)
        );
    }
}

/// RULE: the create is refused when Systems Manager already holds the document name, and no
/// strategy is stored for it — whoever took the name keeps their document.
#[tokio::test]
async fn a_taken_document_name_refuses_the_create_and_stores_no_strategy() {
    // One row per way the name came to be taken: by a document a client created, and by the
    // document an earlier replicated strategy created.
    for taken_by in ["a client's own document", "an earlier replicated strategy"] {
        let router = emulator();
        let name = "contested-document-name";
        let held_type = match taken_by {
            "a client's own document" => {
                let (status, answer) =
                    ssm(&router, "CreateDocument", &command_document_body(name)).await;
                assert_eq!(
                    status, 200,
                    "case {taken_by:?}: CreateDocument expected 200, got {status} / {answer}"
                );
                "Command"
            }
            _ => {
                let created = create_strategy(
                    &router,
                    &json!({
                        "Name": name,
                        "DeploymentDurationInMinutes": 0,
                        "FinalBakeTimeInMinutes": 0,
                        "GrowthFactor": 100,
                        "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
                    }),
                )
                .await;
                assert_eq!(
                    created.status,
                    201,
                    "case {taken_by:?}: the first strategy expected 201, got {} / {}",
                    created.status,
                    String::from_utf8_lossy(&created.body)
                );
                STRATEGY_DOCUMENT_TYPE
            }
        };

        let refused = create_strategy(
            &router,
            &json!({
                "Name": name,
                "DeploymentDurationInMinutes": 20,
                "FinalBakeTimeInMinutes": 10,
                "GrowthFactor": 10,
                "GrowthType": "EXPONENTIAL",
                "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
            }),
        )
        .await;
        assert_eq!(
            refused.status,
            400,
            "case {taken_by:?}: a taken document name must refuse the create, got {} / {}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_code(),
            "BadRequestException",
            "case {taken_by:?}: expected BadRequestException, got {}",
            String::from_utf8_lossy(&refused.body)
        );
        let stated = refused
            .string("Message")
            .unwrap_or_else(|| String::from_utf8_lossy(&refused.body).to_string());
        // The sentence is the DOCUMENT service's own, relayed verbatim inside the clause
        // naming the call it came from — the fixed text is asserted here, so a wording
        // change is a failing test rather than a silent drift, and the per-call request id
        // is asserted by its form rather than by its value.
        let head = format!(
            "Document with same name {name} already exists (Service: \
             AWSSimpleSystemsManagement; Status Code: 400; Error Code: DocumentAlreadyExists; \
             Request ID: "
        );
        assert!(
            stated.starts_with(&head) && stated.ends_with("; Proxy: null)"),
            "case {taken_by:?}: the refusal must relay the document service's own failure \
             ({head:?}…\"; Proxy: null)\"), got {stated:?}"
        );
        let request_id = stated
            .strip_prefix(&head)
            .and_then(|rest| rest.strip_suffix("; Proxy: null)"))
            .unwrap_or_default();
        assert!(
            ::service_common::query_error_envelope::is_request_id(request_id),
            "case {taken_by:?}: the clause must name the relayed call by a request id, got \
             {request_id:?} in {stated:?}"
        );

        // No strategy was stored for the refused create: nothing of this name is reported
        // by the strategy listing beyond the one the row may have created itself, and the
        // document still belongs to whoever took it.
        let answered = list_strategies(&router).await;
        let listing = answered.json();
        assert_eq!(
            answered.status, 200,
            "case {taken_by:?}: ListDeploymentStrategies expected 200, got {listing}"
        );
        let named: Vec<&Value> = listing["Items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|item| item["Name"].as_str() == Some(name))
                    .collect()
            })
            .unwrap_or_default();
        let expected_strategies = usize::from(taken_by == "an earlier replicated strategy");
        assert_eq!(
            named.len(),
            expected_strategies,
            "case {taken_by:?}: expected {expected_strategies} strategy of the contested \
             name, got {named:?}"
        );
        let document = described(&router, name)
            .await
            .unwrap_or_else(|| panic!("case {taken_by:?}: the held document must still exist"));
        assert_eq!(
            document["DocumentType"].as_str(),
            Some(held_type),
            "case {taken_by:?}: the held document must be untouched, got {document}"
        );
    }
}

/// RULE: the refused create leaves the strategy unreadable — the id a refusal reports
/// nothing for cannot be fetched afterwards, because the strategy was never stored.
#[tokio::test]
async fn a_refused_replication_stores_no_strategy_to_read_back() {
    let router = emulator();
    let name = "refused-then-read";
    let (status, answer) = ssm(&router, "CreateDocument", &command_document_body(name)).await;
    assert_eq!(
        status, 200,
        "CreateDocument expected 200, got {status} / {answer}"
    );

    // Every strategy this account holds before the refused create, so the refusal can be
    // shown to have added none.
    let before = list_strategies(&router).await.json();
    let refused = create_strategy(
        &router,
        &json!({
            "Name": name,
            "DeploymentDurationInMinutes": 0,
            "FinalBakeTimeInMinutes": 0,
            "GrowthFactor": 100,
            "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
        }),
    )
    .await;
    assert_eq!(
        refused.status,
        400,
        "expected the create to be refused, got {} / {}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    assert!(
        refused.string("Id").is_none(),
        "a refusal reports no strategy, got {}",
        String::from_utf8_lossy(&refused.body)
    );
    let after = list_strategies(&router).await.json();
    assert_eq!(
        after["Items"], before["Items"],
        "the refused create must store no strategy: before {}, after {}",
        before["Items"], after["Items"]
    );

    // And a strategy of the same name is creatable once the name is free, which is what
    // tells a conflict from a rule against the name itself.
    let (status, answer) = ssm(&router, "DeleteDocument", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "DeleteDocument expected 200, got {status} / {answer}"
    );
    let created = create_strategy(
        &router,
        &json!({
            "Name": name,
            "DeploymentDurationInMinutes": 0,
            "FinalBakeTimeInMinutes": 0,
            "GrowthFactor": 100,
            "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "the create must succeed once the name is free, got {} / {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let id = created.string("Id").expect("the create reports an Id");
    let read = get_strategy(&router, &id).await;
    assert_eq!(
        read.status,
        200,
        "GetDeploymentStrategy expected 200, got {} / {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    assert_eq!(
        read.string("ReplicateTo").as_deref(),
        Some(REPLICATE_TO_SSM_DOCUMENT),
        "the strategy must report the replication it was created with, got {}",
        read.json()
    );
}
