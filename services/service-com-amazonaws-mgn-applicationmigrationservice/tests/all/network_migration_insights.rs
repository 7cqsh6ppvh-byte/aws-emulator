// SPDX-License-Identifier: CC0-1.0

//! `ListNetworkMigrationInsights`, end to end over HTTP.
//!
//! The rules under test:
//!
//! * The listing reports the insights recorded against ONE definition of the account, in
//!   the order the producers recorded them, narrowed by every member the request names —
//!   the execution, the producer, the segment, the construct — and by the `insightTypes`
//!   filter, one `maxResults`-sized page at a time, with a `nextToken` only while
//!   insights remain.
//! * A `networkMigrationDefinitionID` the account holds no record of is the modelled
//!   `ResourceNotFoundException`; a definition nothing has recorded an insight against
//!   reports none.
//! * The listing is a READ: two reads of the same selection answer the same insights.
//!
//! Nothing in this service's pipeline records an insight yet (in AWS a mapping, code
//! generation, deployment or analysis run does), so the insights a read reports are
//! seeded straight into the store, exactly as `source_server_discovery.rs` seeds a fleet
//! no sequence of calls can reach.
//!
//! The harness (`Mgn`, `error_code`, the region and account constants) is the one
//! `application_lifecycle.rs` defines; the network-migration operations are reached under
//! `/network-migration/<Operation>`.

use std::time::{Duration, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::state::NetworkMigrationInsightRecord;

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, OTHER_ACCOUNT};

/// The modelled `http.uri` of `CreateNetworkMigrationDefinition`, without the leading
/// slash the harness adds.
const CREATE_DEFINITION: &str = "network-migration/CreateNetworkMigrationDefinition";

/// The modelled `http.uri` of `ListNetworkMigrationInsights`, likewise.
const LIST: &str = "network-migration/ListNetworkMigrationInsights";

/// The model's `InsightType` values, in model order
/// (`smithy_query(query="shape",shape="InsightType")` → `values`).
const INSIGHT_TYPES: [&str; 8] = [
    "BEHAVIOR_CHANGE",
    "CONTEXT",
    "ERROR",
    "EXCLUDED",
    "INFO",
    "INTENT_GAP",
    "QUESTION",
    "WARNING",
];

/// The model's `InsightLevel` values, likewise
/// (`smithy_query(query="shape",shape="InsightLevel")` → `values`).
const INSIGHT_LEVELS: [&str; 3] = ["CONSTRUCT", "RUN", "SEGMENT"];

/// An id of the model's uuid shape,
/// `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$` (length 36..36) —
/// `InsightID`, `SegmentID`, `ConstructID` and `NetworkMigrationExecutionID` all declare
/// it, so one builder serves every one of them.
fn uuid_shaped(ordinal: usize) -> String {
    let id = format!("{ordinal:08x}-0000-4000-8000-{ordinal:012x}");
    assert_eq!(
        id.len(),
        36,
        "case {ordinal:?}: a seeded uuid-shaped id must be 36 characters, got {id:?}"
    );
    id
}

/// One seeded insight: which run it is about, which producer recorded it and what it
/// relates to. The rows vary along every member the listing narrows by.
struct Seeded {
    ordinal: usize,
    account: &'static str,
    definition: usize,
    execution: Option<usize>,
    producer: &'static str,
    segment: Option<usize>,
    construct: Option<usize>,
    insight_type: &'static str,
    level: &'static str,
}

/// The insights every narrowing case below selects from: two executions, two producers,
/// two segments, two constructs, four insight types and three levels — plus one insight
/// of ANOTHER definition and one of ANOTHER account, neither of which the listing may
/// report.
fn seeded_insights() -> Vec<Seeded> {
    vec![
        Seeded {
            ordinal: 0,
            account: EMULATOR_ACCOUNT,
            definition: 0,
            execution: Some(1),
            producer: "mapping-job-1",
            segment: None,
            construct: None,
            insight_type: "INFO",
            level: "RUN",
        },
        Seeded {
            ordinal: 1,
            account: EMULATOR_ACCOUNT,
            definition: 0,
            execution: Some(1),
            producer: "mapping-job-1",
            segment: Some(10),
            construct: None,
            insight_type: "WARNING",
            level: "SEGMENT",
        },
        Seeded {
            ordinal: 2,
            account: EMULATOR_ACCOUNT,
            definition: 0,
            execution: Some(1),
            producer: "analyze-job-2",
            segment: Some(10),
            construct: Some(20),
            insight_type: "INTENT_GAP",
            level: "CONSTRUCT",
        },
        Seeded {
            ordinal: 3,
            account: EMULATOR_ACCOUNT,
            definition: 0,
            execution: Some(2),
            producer: "analyze-job-2",
            segment: Some(11),
            construct: Some(21),
            insight_type: "ERROR",
            level: "CONSTRUCT",
        },
        Seeded {
            ordinal: 4,
            account: EMULATOR_ACCOUNT,
            definition: 0,
            execution: None,
            producer: "ListNetworkMigrationInsights",
            segment: None,
            construct: None,
            insight_type: "CONTEXT",
            level: "RUN",
        },
        Seeded {
            ordinal: 5,
            account: EMULATOR_ACCOUNT,
            definition: 1,
            execution: Some(1),
            producer: "mapping-job-1",
            segment: None,
            construct: None,
            insight_type: "INFO",
            level: "RUN",
        },
        Seeded {
            ordinal: 6,
            account: OTHER_ACCOUNT,
            definition: 0,
            execution: Some(1),
            producer: "mapping-job-1",
            segment: None,
            construct: None,
            insight_type: "INFO",
            level: "RUN",
        },
    ]
}

/// Create a network migration definition through the service's own operation, answering
/// its `networkMigrationDefinitionID`.
async fn create_definition(mgn: &Mgn, name: &str) -> String {
    let (status, created) = mgn
        .call(
            CREATE_DEFINITION,
            &json!({
                "name": name,
                "targetS3Configuration": {
                    "s3Bucket": "migration-artifacts",
                    "s3BucketOwner": EMULATOR_ACCOUNT,
                },
                "targetNetwork": {"topology": "ISOLATED_VPC"},
            }),
        )
        .await;
    assert_eq!(
        status, 201,
        "CreateNetworkMigrationDefinition expected 201, got {status} with {created:?}"
    );
    created["networkMigrationDefinitionID"]
        .as_str()
        .unwrap_or_else(|| panic!("no networkMigrationDefinitionID in {created:?}"))
        .to_string()
}

/// Seed [`seeded_insights`] into the store against `definitions`, answering the insight
/// ids of the FIRST definition in the order they were recorded — the order the listing
/// must report them in.
fn seed(mgn: &Mgn, definitions: &[String]) -> Vec<String> {
    let store = mgn.store();
    let mut state = store.lock();
    let mut recorded = Vec::new();
    for row in seeded_insights() {
        let insight_id = uuid_shaped(row.ordinal);
        let definition_id = definitions[row.definition].clone();
        let stored = state.insert_network_migration_insight(NetworkMigrationInsightRecord {
            insight_id: insight_id.clone(),
            network_migration_definition_id: definition_id,
            network_migration_execution_id: row.execution.map(uuid_shaped),
            account_id: row.account.to_string(),
            producer_id: Some(row.producer.to_string()),
            producer_type: Some(if row.producer.contains("job") {
                "JOB".to_string()
            } else {
                "API".to_string()
            }),
            producer_name: Some("MAPPING".to_string()),
            segment_id: row.segment.map(uuid_shaped),
            construct_id: row.construct.map(uuid_shaped),
            insight_level: Some(row.level.to_string()),
            insight_type: Some(row.insight_type.to_string()),
            insight_code: Some(format!("INSIGHT_{}", row.ordinal)),
            insight_message: Some(format!("insight {} of the seeded run", row.ordinal)),
            insight_topic: Some("networking".to_string()),
            created_at: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + row.ordinal as u64)),
        });
        assert!(stored, "seeding insight {} must store it", row.ordinal);
        if row.account == EMULATOR_ACCOUNT && row.definition == 0 {
            recorded.push(insight_id);
        }
    }
    recorded
}

/// The insight ids a listing answered, in the order it reported them.
fn reported_ids(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            item["insightID"]
                .as_str()
                .unwrap_or_else(|| panic!("no insightID in {item:?}"))
                .to_string()
        })
        .collect()
}

/// The listing reports the account's insights for the definition the request names, in
/// the order the producers recorded them, with every member of the record it holds — and
/// reports neither another definition's insights nor another account's.
#[tokio::test]
async fn the_listing_reports_the_definitions_recorded_insights() {
    let mgn = Mgn::new();
    mgn.initialize().await;
    let definitions = vec![
        create_definition(&mgn, "first-plan").await,
        create_definition(&mgn, "second-plan").await,
    ];
    let recorded = seed(&mgn, &definitions);

    let (status, listed) = mgn
        .call(
            LIST,
            &json!({"networkMigrationDefinitionID": definitions[0].clone()}),
        )
        .await;
    assert_eq!(
        status, 200,
        "ListNetworkMigrationInsights expected 200, got {status} with {listed:?}"
    );
    assert_eq!(
        reported_ids(&listed),
        recorded,
        "the listing must report this definition's insights in the recorded order, got {listed:?}"
    );

    // Every member of the stored record is reported, including the message structure.
    let first = &listed["items"][0];
    assert_eq!(
        first["networkMigrationDefinitionID"].as_str(),
        Some(definitions[0].as_str()),
        "the insight names the definition it belongs to, got {first:?}"
    );
    assert_eq!(
        first["insightMessage"],
        json!({
            "code": "INSIGHT_0",
            "message": "insight 0 of the seeded run",
            "topic": "networking",
        }),
        "the insight reports the message its producer recorded, got {first:?}"
    );
    assert!(
        first["createdAt"].is_number(),
        "the insight reports the instant it was recorded, got {first:?}"
    );
    assert!(
        INSIGHT_TYPES.contains(&first["insightType"].as_str().unwrap_or_default()),
        "the insight's type is one the model declares, got {first:?}"
    );
    assert!(
        INSIGHT_LEVELS.contains(&first["insightLevel"].as_str().unwrap_or_default()),
        "the insight's level is one the model declares, got {first:?}"
    );

    // The second definition reports only its own insight.
    let (_, other) = mgn
        .call(
            LIST,
            &json!({"networkMigrationDefinitionID": definitions[1].clone()}),
        )
        .await;
    assert_eq!(
        reported_ids(&other),
        vec![uuid_shaped(5)],
        "the listing must report only the named definition's insights, got {other:?}"
    );

    // A READ: the same selection answers the same insights again.
    let (_, again) = mgn
        .call(
            LIST,
            &json!({"networkMigrationDefinitionID": definitions[0].clone()}),
        )
        .await;
    assert_eq!(
        again, listed,
        "two reads of one selection must answer the same insights, got {again:?}"
    );
}

/// Each narrowing the request can ask for selects exactly the insights that satisfy it,
/// and several of them select what satisfies all.
#[tokio::test]
async fn every_narrowing_selects_the_insights_that_satisfy_it() {
    let mgn = Mgn::new();
    mgn.initialize().await;
    let definitions = vec![
        create_definition(&mgn, "first-plan").await,
        create_definition(&mgn, "second-plan").await,
    ];
    seed(&mgn, &definitions);

    // (case, the narrowing, the ordinals it must select)
    let rows: Vec<(&str, Value, Vec<usize>)> = vec![
        ("no narrowing", json!({}), vec![0, 1, 2, 3, 4]),
        (
            "one execution",
            json!({"networkMigrationExecutionID": uuid_shaped(1)}),
            vec![0, 1, 2],
        ),
        (
            "the other execution",
            json!({"networkMigrationExecutionID": uuid_shaped(2)}),
            vec![3],
        ),
        (
            "an execution nothing recorded against",
            json!({"networkMigrationExecutionID": uuid_shaped(9)}),
            vec![],
        ),
        (
            "one producer",
            json!({"producerID": "mapping-job-1"}),
            vec![0, 1],
        ),
        (
            "an API producer",
            json!({"producerID": "ListNetworkMigrationInsights"}),
            vec![4],
        ),
        ("one segment", json!({"segmentID": uuid_shaped(10)}), vec![1, 2]),
        (
            "one construct",
            json!({"constructID": uuid_shaped(20)}),
            vec![2],
        ),
        (
            "one insight type",
            json!({"filters": {"insightTypes": ["WARNING"]}}),
            vec![1],
        ),
        (
            "several insight types",
            json!({"filters": {"insightTypes": ["INFO", "ERROR"]}}),
            vec![0, 3],
        ),
        (
            "an insight type nothing carries",
            json!({"filters": {"insightTypes": ["EXCLUDED"]}}),
            vec![],
        ),
        (
            "an empty insight-type list narrows nothing",
            json!({"filters": {"insightTypes": []}}),
            vec![0, 1, 2, 3, 4],
        ),
        (
            "an execution and a producer together",
            json!({
                "networkMigrationExecutionID": uuid_shaped(1),
                "producerID": "analyze-job-2",
            }),
            vec![2],
        ),
        (
            "a segment and a type that no insight satisfies together",
            json!({
                "segmentID": uuid_shaped(11),
                "filters": {"insightTypes": ["WARNING"]},
            }),
            vec![],
        ),
    ];

    for (case, narrowing, expected) in rows {
        let mut request = narrowing.clone();
        request["networkMigrationDefinitionID"] = json!(definitions[0].clone());
        let (status, listed) = mgn.call(LIST, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {listed:?}"
        );
        assert_eq!(
            reported_ids(&listed),
            expected
                .iter()
                .map(|ordinal| uuid_shaped(*ordinal))
                .collect::<Vec<_>>(),
            "case {case:?}: the narrowing must select exactly those insights, got {listed:?}"
        );
    }
}

/// The listing pages the selection: a `maxResults` page carries a `nextToken` only while
/// insights remain, and following the tokens reports every insight exactly once.
#[tokio::test]
async fn the_listing_pages_the_selection() {
    let mgn = Mgn::new();
    mgn.initialize().await;
    let definitions = vec![
        create_definition(&mgn, "first-plan").await,
        create_definition(&mgn, "second-plan").await,
    ];
    let recorded = seed(&mgn, &definitions);

    for page_size in [1usize, 2, 5, 1000] {
        let mut seen = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = json!({
                "networkMigrationDefinitionID": definitions[0].clone(),
                "maxResults": page_size,
            });
            if let Some(token) = token.as_deref() {
                request["nextToken"] = json!(token);
            }
            let (status, page) = mgn.call(LIST, &request).await;
            assert_eq!(
                status, 200,
                "page size {page_size}: expected 200, got {status} with {page:?}"
            );
            let items = reported_ids(&page);
            assert!(
                items.len() <= page_size,
                "page size {page_size}: a page carries at most that many insights, got {}",
                items.len()
            );
            seen.extend(items);
            token = page["nextToken"].as_str().map(ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, recorded,
            "page size {page_size}: following the tokens must report every insight once, in the \
             recorded order, got {seen:?}"
        );
    }

    // A token this service never issued cannot be resumed.
    let (status, answer) = mgn
        .call(
            LIST,
            &json!({
                "networkMigrationDefinitionID": definitions[0].clone(),
                "nextToken": "not-a-token",
            }),
        )
        .await;
    assert_eq!(
        (status, error_code(&answer)),
        (400, "ValidationException"),
        "an unissued nextToken must be refused, got {status} with {answer:?}"
    );
}

/// A definition the account holds no record of is the modelled not-found; a definition
/// nothing has recorded an insight against reports none.
#[tokio::test]
async fn an_unknown_definition_is_refused_and_an_empty_one_reports_nothing() {
    let mgn = Mgn::new();
    mgn.initialize().await;
    let definition_id = create_definition(&mgn, "quiet-plan").await;

    let (status, listed) = mgn
        .call(
            LIST,
            &json!({"networkMigrationDefinitionID": definition_id.clone()}),
        )
        .await;
    assert_eq!(
        (status, listed["items"].as_array().map(Vec::len)),
        (200, Some(0)),
        "a definition nothing recorded an insight against must report none, got {status} with \
         {listed:?}"
    );
    assert!(
        listed["nextToken"].is_null(),
        "an exhausted selection issues no token, got {listed:?}"
    );

    // Ids differing in their body characters, inside the modelled
    // `^nmd-[0-9a-zA-Z]{17}$` (length 21..21).
    for id in [
        "nmd-00000000000000000",
        "nmd-zzzzzzzzzzzzzzzzz",
        "nmd-A1b2C3d4E5f6G7h8I",
    ] {
        let (status, answer) = mgn
            .call(LIST, &json!({"networkMigrationDefinitionID": id}))
            .await;
        assert_eq!(
            (status, error_code(&answer)),
            (404, "ResourceNotFoundException"),
            "case {id:?}: expected 404 ResourceNotFoundException, got {status} with {answer:?}"
        );
        assert_eq!(
            answer["message"].as_str(),
            Some(format!("NetworkMigrationDefinition with Id: '{id}' was not found").as_str()),
            "case {id:?}: the refusal names the kind and the requested id, got {:?}",
            answer["message"]
        );
    }
}
