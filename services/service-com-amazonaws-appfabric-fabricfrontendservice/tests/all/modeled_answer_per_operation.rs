// SPDX-License-Identifier: CC0-1.0

//! The ANSWER every operation of this service gives a request it accepts, driven over
//! the wire (restJson1) through the same router the emulator boots.
//!
//! RULE: a request a modelled operation accepts is answered on the route that
//! operation's own `@http` binding names, with the status that binding declares — the
//! `code` it states, or 200 where it states none — carrying every output member the
//! model makes `@required` for it, and carrying no response member at all where the
//! declared status is the one whose output shape has none.
//!
//! [`MODELED`] is that contract for all 26 operations the service binds, read off the
//! model with `smithy_query(query="digest",
//! model_path="services/service-com-amazonaws-appfabric-fabricfrontendservice/smithy-model/com-amazonaws-appfabric-fabricfrontendservice.json")`
//! for the route and the status, and `smithy_query(query="operation", operation="…")`
//! for each operation's `@required` output members. Two tests read it: the first checks
//! it against what each handler DECLARES to the framework (its
//! `Operation::SUCCESS_STATUS`, and the route carried by its `INPUT_SCHEMA`, which the
//! `smithy_model!` macro renders from the model at build time), the second walks the
//! whole resource chain — every one of the 26 operations, once — and checks it against
//! what the emulator ANSWERS. A model whose route or status moves while a handler keeps
//! the one it was scaffolded with fails here, instead of being served wrongly in
//! silence.
//!
//! The harness (the router, `Answer`, `encode`, `arn_of`) is the one
//! `app_bundle_ingestion_lifecycle` already builds.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_appfabric_fabricfrontendservice::ops;
use smithy_server_runtime::Operation;

use crate::app_bundle_ingestion_lifecycle::{arn_of, encode, Answer, Emulator};

/// The one status of this model whose output shape has no members at all, which every
/// `Delete*` operation of the service declares.
const NO_CONTENT: u16 = 204;

/// What the model binds to ONE operation.
struct Modeled {
    /// The routing key the model names the operation by.
    operation: &'static str,
    /// Its `@http` route, as `<method> <uri template>`.
    route: &'static str,
    /// The status a request it accepts is answered with.
    status: u16,
    /// An output member the model makes `@required`, where the operation has one.
    required_output: Option<&'static str>,
}

/// Every operation this service binds, with the route, status and required output
/// member the model gives it (see the module header for the calls these were read
/// from).
const MODELED: &[Modeled] = &[
    Modeled {
        operation: "BatchGetUserAccessTasks",
        route: "POST /useraccess/batchget",
        status: 200,
        required_output: None,
    },
    Modeled {
        operation: "ConnectAppAuthorization",
        route: "POST /appbundles/{appBundleIdentifier}/appauthorizations/{appAuthorizationIdentifier}/connect",
        status: 200,
        required_output: Some("appAuthorizationSummary"),
    },
    Modeled {
        operation: "CreateAppAuthorization",
        route: "POST /appbundles/{appBundleIdentifier}/appauthorizations",
        status: 201,
        required_output: Some("appAuthorization"),
    },
    Modeled {
        operation: "CreateAppBundle",
        route: "POST /appbundles",
        status: 201,
        required_output: Some("appBundle"),
    },
    Modeled {
        operation: "CreateIngestion",
        route: "POST /appbundles/{appBundleIdentifier}/ingestions",
        status: 201,
        required_output: Some("ingestion"),
    },
    Modeled {
        operation: "CreateIngestionDestination",
        route: "POST /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}/ingestiondestinations",
        status: 201,
        required_output: Some("ingestionDestination"),
    },
    Modeled {
        operation: "DeleteAppAuthorization",
        route: "DELETE /appbundles/{appBundleIdentifier}/appauthorizations/{appAuthorizationIdentifier}",
        status: NO_CONTENT,
        required_output: None,
    },
    Modeled {
        operation: "DeleteAppBundle",
        route: "DELETE /appbundles/{appBundleIdentifier}",
        status: NO_CONTENT,
        required_output: None,
    },
    Modeled {
        operation: "DeleteIngestion",
        route: "DELETE /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}",
        status: NO_CONTENT,
        required_output: None,
    },
    Modeled {
        operation: "DeleteIngestionDestination",
        route: "DELETE /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}/ingestiondestinations/{ingestionDestinationIdentifier}",
        status: NO_CONTENT,
        required_output: None,
    },
    Modeled {
        operation: "GetAppAuthorization",
        route: "GET /appbundles/{appBundleIdentifier}/appauthorizations/{appAuthorizationIdentifier}",
        status: 200,
        required_output: Some("appAuthorization"),
    },
    Modeled {
        operation: "GetAppBundle",
        route: "GET /appbundles/{appBundleIdentifier}",
        status: 200,
        required_output: Some("appBundle"),
    },
    Modeled {
        operation: "GetIngestion",
        route: "GET /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}",
        status: 200,
        required_output: Some("ingestion"),
    },
    Modeled {
        operation: "GetIngestionDestination",
        route: "GET /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}/ingestiondestinations/{ingestionDestinationIdentifier}",
        status: 200,
        required_output: Some("ingestionDestination"),
    },
    Modeled {
        operation: "ListAppAuthorizations",
        route: "GET /appbundles/{appBundleIdentifier}/appauthorizations",
        status: 200,
        required_output: Some("appAuthorizationSummaryList"),
    },
    Modeled {
        operation: "ListAppBundles",
        route: "GET /appbundles",
        status: 200,
        required_output: Some("appBundleSummaryList"),
    },
    Modeled {
        operation: "ListIngestionDestinations",
        route: "GET /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}/ingestiondestinations",
        status: 200,
        required_output: Some("ingestionDestinations"),
    },
    Modeled {
        operation: "ListIngestions",
        route: "GET /appbundles/{appBundleIdentifier}/ingestions",
        status: 200,
        required_output: Some("ingestions"),
    },
    Modeled {
        operation: "ListTagsForResource",
        route: "GET /tags/{resourceArn}",
        status: 200,
        required_output: None,
    },
    Modeled {
        operation: "StartIngestion",
        route: "POST /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}/start",
        status: 200,
        required_output: None,
    },
    Modeled {
        operation: "StartUserAccessTasks",
        route: "POST /useraccess/start",
        status: 201,
        required_output: None,
    },
    Modeled {
        operation: "StopIngestion",
        route: "POST /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}/stop",
        status: 200,
        required_output: None,
    },
    Modeled {
        operation: "TagResource",
        route: "POST /tags/{resourceArn}",
        status: 200,
        required_output: None,
    },
    Modeled {
        operation: "UntagResource",
        route: "DELETE /tags/{resourceArn}",
        status: 200,
        required_output: None,
    },
    Modeled {
        operation: "UpdateAppAuthorization",
        route: "PATCH /appbundles/{appBundleIdentifier}/appauthorizations/{appAuthorizationIdentifier}",
        status: 200,
        required_output: Some("appAuthorization"),
    },
    Modeled {
        operation: "UpdateIngestionDestination",
        route: "PATCH /appbundles/{appBundleIdentifier}/ingestions/{ingestionIdentifier}/ingestiondestinations/{ingestionDestinationIdentifier}",
        status: 200,
        required_output: Some("ingestionDestination"),
    },
];

/// The row [`MODELED`] carries for `operation`.
#[track_caller]
fn modeled(operation: &str) -> &'static Modeled {
    MODELED
        .iter()
        .find(|row| row.operation == operation)
        .unwrap_or_else(|| panic!("case {operation:?}: the modelled table must carry it"))
}

/// What one operation DECLARES to the framework: the status it answers a success with,
/// and the route its model-rendered input schema carries.
struct Declared {
    status: u16,
    route: String,
}

/// One table entry, read off the operation itself rather than written out, so an entry
/// cannot claim a route or a status the operation does not declare.
fn declared<O: Operation>() -> (&'static str, Declared) {
    let route = O::INPUT_SCHEMA
        .http()
        .map(|binding| format!("{} {}", binding.method(), binding.uri()))
        .unwrap_or_default();
    (
        O::NAME,
        Declared {
            status: O::SUCCESS_STATUS,
            route,
        },
    )
}

/// Every operation of this service as its handler declares it. The engine is a type
/// parameter nothing here reads (each operation holds its own), so the unit type stands
/// in for one.
fn declarations() -> BTreeMap<&'static str, Declared> {
    BTreeMap::from([
        declared::<ops::batch_get_user_access_tasks::BatchGetUserAccessTasks<()>>(),
        declared::<ops::connect_app_authorization::ConnectAppAuthorization<()>>(),
        declared::<ops::create_app_authorization::CreateAppAuthorization<()>>(),
        declared::<ops::create_app_bundle::CreateAppBundle<()>>(),
        declared::<ops::create_ingestion::CreateIngestion<()>>(),
        declared::<ops::create_ingestion_destination::CreateIngestionDestination<()>>(),
        declared::<ops::delete_app_authorization::DeleteAppAuthorization<()>>(),
        declared::<ops::delete_app_bundle::DeleteAppBundle<()>>(),
        declared::<ops::delete_ingestion::DeleteIngestion<()>>(),
        declared::<ops::delete_ingestion_destination::DeleteIngestionDestination<()>>(),
        declared::<ops::get_app_authorization::GetAppAuthorization<()>>(),
        declared::<ops::get_app_bundle::GetAppBundle<()>>(),
        declared::<ops::get_ingestion::GetIngestion<()>>(),
        declared::<ops::get_ingestion_destination::GetIngestionDestination<()>>(),
        declared::<ops::list_app_authorizations::ListAppAuthorizations<()>>(),
        declared::<ops::list_app_bundles::ListAppBundles<()>>(),
        declared::<ops::list_ingestion_destinations::ListIngestionDestinations<()>>(),
        declared::<ops::list_ingestions::ListIngestions<()>>(),
        declared::<ops::list_tags_for_resource::ListTagsForResource<()>>(),
        declared::<ops::start_ingestion::StartIngestion<()>>(),
        declared::<ops::start_user_access_tasks::StartUserAccessTasks<()>>(),
        declared::<ops::stop_ingestion::StopIngestion<()>>(),
        declared::<ops::tag_resource::TagResource<()>>(),
        declared::<ops::untag_resource::UntagResource<()>>(),
        declared::<ops::update_app_authorization::UpdateAppAuthorization<()>>(),
        declared::<ops::update_ingestion_destination::UpdateIngestionDestination<()>>(),
    ])
}

/// RULE, at the seam where the handlers meet the model: every operation declares to the
/// framework the route and the success status its own `@http` binding carries.
///
/// The declared values come from the operations themselves — `SUCCESS_STATUS` is written
/// in the handler, while `INPUT_SCHEMA` is rendered from the model — so a model whose
/// route or status moved for an operation whose handler did not shows up as a mismatch
/// on that row.
#[test]
fn every_operation_declares_the_route_and_status_the_model_binds_to_it() {
    let declarations = declarations();
    assert_eq!(
        declarations.len(),
        MODELED.len(),
        "case all operations: the service declares {} operation(s), the model binds {}: {:?}",
        declarations.len(),
        MODELED.len(),
        declarations.keys().collect::<Vec<_>>()
    );
    for row in MODELED {
        let Some(declared) = declarations.get(row.operation) else {
            panic!(
                "case {:?}: no handler declares it, declared are {:?}",
                row.operation,
                declarations.keys().collect::<Vec<_>>()
            );
        };
        assert_eq!(
            declared.status, row.status,
            "case {:?}: expected the modelled status {}, got {}",
            row.operation, row.status, declared.status
        );
        assert_eq!(
            declared.route, row.route,
            "case {:?}: expected the modelled route {:?}, got {:?}",
            row.operation, row.route, declared.route
        );
    }
}

/// One answer, against the row [`MODELED`] carries for the operation that served it.
#[track_caller]
fn assert_modeled_answer(operation: &str, answer: &Answer, served: &mut BTreeSet<&'static str>) {
    let row = modeled(operation);
    assert_eq!(
        answer.status, row.status,
        "case {:?}: expected HTTP {}, got {} with body {}",
        row.operation, row.status, answer.status, answer.body
    );
    if let Some(member) = row.required_output {
        assert!(
            answer.body.get(member).is_some(),
            "case {:?}: expected the modelled output member {member:?}, got body {}",
            row.operation,
            answer.body
        );
    }
    if row.status == NO_CONTENT {
        let carries = answer
            .body
            .as_object()
            .is_some_and(|members| !members.is_empty());
        assert!(
            !carries,
            "case {:?}: expected no response member with HTTP {NO_CONTENT}, got {}",
            row.operation,
            answer.body
        );
    }
    served.insert(row.operation);
}

/// The one `taskId` a `StartUserAccessTasks` answer reports, which is what
/// `BatchGetUserAccessTasks` polls back by.
#[track_caller]
fn first_task_id(answer: &Answer) -> String {
    answer
        .body
        .get("userAccessTasksList")
        .and_then(Value::as_array)
        .and_then(|tasks| tasks.first())
        .and_then(|task| task.get("taskId"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a started task carrying a taskId, got {}", answer.body))
        .to_string()
}

/// RULE, over the wire: every one of the 26 operations answers a request it accepts with
/// the status and the modelled output members [`MODELED`] carries for it.
///
/// The walk is the service's whole resource chain, in the order its own preconditions
/// require — a bundle, its tags, an app authorization, the connect handshake, an
/// ingestion, its destination, the enable/disable pair, the user access tasks, and then
/// the deletes from the leaf up — so each row is an operation answering on real stored
/// state rather than on a refusal. Every row of the table is reached exactly once, which
/// the final assertion pins.
#[tokio::test]
async fn every_operation_answers_the_status_and_body_the_model_declares() {
    let emulator = Emulator::new();
    let mut served: BTreeSet<&'static str> = BTreeSet::new();

    // The bundle every other resource of this service hangs off.
    let created = emulator
        .create_app_bundle(json!({"tags": [{"key": "team", "value": "audit"}]}))
        .await;
    assert_modeled_answer("CreateAppBundle", &created, &mut served);
    let bundle = arn_of(&created.body, "appBundle");

    assert_modeled_answer(
        "GetAppBundle",
        &emulator.get_app_bundle(&bundle).await,
        &mut served,
    );
    assert_modeled_answer(
        "ListAppBundles",
        &emulator.call("GET", "/appbundles", None).await,
        &mut served,
    );

    // The tagging trio, on the bundle's ARN.
    let tags_uri = format!("/tags/{}", encode(&bundle));
    assert_modeled_answer(
        "TagResource",
        &emulator
            .call(
                "POST",
                &tags_uri,
                Some(json!({"tags": [{"key": "env", "value": "test"}]})),
            )
            .await,
        &mut served,
    );
    assert_modeled_answer(
        "ListTagsForResource",
        &emulator.call("GET", &tags_uri, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "UntagResource",
        &emulator
            .call(
                "DELETE",
                &format!("{tags_uri}?tagKeys={}", encode("env")),
                None,
            )
            .await,
        &mut served,
    );

    // An app authorization for one (app, tenant) pair, and the handshake that makes it
    // usable. `apiKey` is the authorization type whose handshake this emulator completes
    // on the call itself, which is what the ingestion below depends on.
    let authorizations = format!("/appbundles/{}/appauthorizations", encode(&bundle));
    let authorized = emulator
        .call(
            "POST",
            &authorizations,
            Some(json!({
                "app": "SLACK",
                "authType": "apiKey",
                "credential": {"apiKeyCredential": {"apiKey": "placeholder-api-key"}},
                "tenant": {"tenantIdentifier": "t-1", "tenantDisplayName": "Tenant one"},
            })),
        )
        .await;
    assert_modeled_answer("CreateAppAuthorization", &authorized, &mut served);
    let authorization = authorized
        .body
        .get("appAuthorization")
        .and_then(|held| held.get("appAuthorizationArn"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected an appAuthorizationArn in {}", authorized.body))
        .to_string();
    let authorization_uri = format!("{authorizations}/{}", encode(&authorization));

    assert_modeled_answer(
        "GetAppAuthorization",
        &emulator.call("GET", &authorization_uri, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "ListAppAuthorizations",
        &emulator.call("GET", &authorizations, None).await,
        &mut served,
    );
    // Re-stating the stored tenant identifier renames the tenant without moving the
    // authorization off the pair an ingestion is held for.
    assert_modeled_answer(
        "UpdateAppAuthorization",
        &emulator
            .call(
                "PATCH",
                &authorization_uri,
                Some(
                    json!({"tenant": {"tenantIdentifier": "t-1", "tenantDisplayName": "Tenant one, renamed"}}),
                ),
            )
            .await,
        &mut served,
    );
    assert_modeled_answer(
        "ConnectAppAuthorization",
        &emulator
            .call("POST", &format!("{authorization_uri}/connect"), Some(json!({})))
            .await,
        &mut served,
    );

    // The ingestion of that pair's data, and its destination.
    let ingestions = format!("/appbundles/{}/ingestions", encode(&bundle));
    let ingested = emulator
        .call(
            "POST",
            &ingestions,
            Some(json!({"app": "SLACK", "tenantId": "t-1", "ingestionType": "auditLog"})),
        )
        .await;
    assert_modeled_answer("CreateIngestion", &ingested, &mut served);
    let ingestion = arn_of(&ingested.body, "ingestion");
    let ingestion_uri = format!("{ingestions}/{}", encode(&ingestion));

    assert_modeled_answer(
        "GetIngestion",
        &emulator.call("GET", &ingestion_uri, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "ListIngestions",
        &emulator.call("GET", &ingestions, None).await,
        &mut served,
    );

    let destinations = format!("{ingestion_uri}/ingestiondestinations");
    let delivered = emulator
        .call(
            "POST",
            &destinations,
            Some(json!({
                "processingConfiguration": {"auditLog": {"schema": "ocsf", "format": "json"}},
                "destinationConfiguration": {"auditLog": {"destination": {
                    "s3Bucket": {"bucketName": "audit-logs-bucket"}
                }}},
            })),
        )
        .await;
    assert_modeled_answer("CreateIngestionDestination", &delivered, &mut served);
    let destination = arn_of(&delivered.body, "ingestionDestination");
    let destination_uri = format!("{destinations}/{}", encode(&destination));

    assert_modeled_answer(
        "GetIngestionDestination",
        &emulator.call("GET", &destination_uri, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "ListIngestionDestinations",
        &emulator.call("GET", &destinations, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "UpdateIngestionDestination",
        &emulator
            .call(
                "PATCH",
                &destination_uri,
                Some(json!({"destinationConfiguration": {"auditLog": {"destination": {
                    "firehoseStream": {"streamName": "audit-log-stream"}
                }}}})),
            )
            .await,
        &mut served,
    );

    // The enable/disable pair, each of which has a move to make in this order.
    assert_modeled_answer(
        "StartIngestion",
        &emulator
            .call("POST", &format!("{ingestion_uri}/start"), Some(json!({})))
            .await,
        &mut served,
    );
    assert_modeled_answer(
        "StopIngestion",
        &emulator
            .call("POST", &format!("{ingestion_uri}/stop"), Some(json!({})))
            .await,
        &mut served,
    );

    // The user access pair: a search over the bundle's connected authorizations, polled
    // back by the task id it minted. Whichever status the task has reached, the poll is
    // answered — this row is about the answer, not about the search.
    let started = emulator
        .call(
            "POST",
            "/useraccess/start",
            Some(json!({"appBundleIdentifier": bundle, "email": "user@example.com"})),
        )
        .await;
    assert_modeled_answer("StartUserAccessTasks", &started, &mut served);
    assert_modeled_answer(
        "BatchGetUserAccessTasks",
        &emulator
            .call(
                "POST",
                "/useraccess/batchget",
                Some(json!({
                    "appBundleIdentifier": bundle,
                    "taskIdList": [first_task_id(&started)],
                })),
            )
            .await,
        &mut served,
    );

    // The deletes, from the leaf up: each level documents the one below it as its
    // precondition.
    assert_modeled_answer(
        "DeleteIngestionDestination",
        &emulator.call("DELETE", &destination_uri, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "DeleteIngestion",
        &emulator.call("DELETE", &ingestion_uri, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "DeleteAppAuthorization",
        &emulator.call("DELETE", &authorization_uri, None).await,
        &mut served,
    );
    assert_modeled_answer(
        "DeleteAppBundle",
        &emulator.delete_app_bundle(&bundle).await,
        &mut served,
    );

    let bound: BTreeSet<&'static str> = MODELED.iter().map(|row| row.operation).collect();
    assert_eq!(
        served, bound,
        "case all operations: every operation the model binds must be answered by the walk, \
         missing {:?}",
        bound.difference(&served).collect::<Vec<_>>()
    );
}
