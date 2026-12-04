// SPDX-License-Identifier: CC0-1.0

//! What a CONDITIONAL write of an `AMAZON_DYNAMODB` data source comes to when the table refuses
//! it, and what a write through a VERSIONED one leaves behind — in the base table and in the log
//! of changes beside it.
//!
//! Three rules are asserted here, each over a set of inputs rather than over one request:
//!
//! 1. a single-item write whose CONDITION did not hold reads as a SUCCESS exactly when the write
//!    CARRIES the row it would have left and that row is the one the key already holds — modulo
//!    the attributes the condition leaves out of the comparison — and is reported as the refusal
//!    the table answered otherwise, a delete and an update among them, since neither carries such
//!    a row (`src/service/graphql_api/dynamodb/conditional.rs`);
//! 2. the row a versioned delete leaves in the base table is kept for the retention window the
//!    data source states, and a window of NO minutes keeps it for no time at all, so the row is
//!    removed outright and the change is observable only through the log
//!    (`DeltaSyncConfig$baseTableTTL`);
//! 3. every accepted write of a versioned data source appends ONE record to the delta sync table
//!    it configures, keyed by the partition the write names and carrying the index attributes
//!    only where the write asks for them
//!    (`src/service/graphql_api/dynamodb/delta_sync.rs`).
//!
//! Every assertion reads what the TABLES hold through DynamoDB's own API, so a write that did not
//! reach them cannot pass.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_iam_realtime_dynamodb_flow::{create_role, dynamodb};
use crate::graphql_api_mapping_template_resolvers::{
    install_schema, post_graphql, GraphqlApi, REGION,
};

/// The three tables the suite's data sources address: the one a plain conditional write claims a
/// key of, the base table a versioned data source writes, and the log its changes are appended
/// to.
const CLAIMS_TABLE: &str = "appsync-conditional-claims";
const TICKETS_TABLE: &str = "appsync-delta-tickets";
const LOG_TABLE: &str = "appsync-delta-tickets-log";

/// The attributes each of them is keyed by. The base table is keyed by a PARTITION and a SORT
/// key, so what a log record names the item it changed by is asserted over a composite key, and
/// the log by the two attributes a delta sync table is created with.
const CLAIM_KEY: &str = "id";
const TICKET_PARTITION_KEY: &str = "ticketId";
const TICKET_SORT_KEY: &str = "org";
const LOG_PARTITION_KEY: &str = "ds_pk";
const LOG_SORT_KEY: &str = "ds_sk";

/// The data sources the resolvers are bound to: the plain one, and the two versioned ones whose
/// only difference is how long the row a delete leaves is kept.
const CLAIMS_SOURCE: &str = "Claims";
const PURGING_SOURCE: &str = "TicketsPurging";
const RETAINING_SOURCE: &str = "TicketsRetaining";

/// "The number of minutes that an Item is stored in the data source"
/// (`DeltaSyncConfig$baseTableTTL`) of the two versioned data sources: none at all, and a window
/// long enough that nothing the suite writes is reapable while a case reads it.
const NO_RETENTION_MINUTES: i64 = 0;
const RETENTION_MINUTES: i64 = 60;

/// The partition the write that names one logs its changes under.
const CUSTOM_PARTITION: &str = "ops";

/// How long a case waits for a state the clock owes, and how often it looks again. Generous:
/// what is under test is what the endpoint answers, never how fast the host gets there.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const POLL_SPACING: Duration = Duration::from_millis(50);

/// The schema every API of this suite is created with.
const SCHEMA: &str = "schema { query: Query mutation: Mutation }\n\
     \n\
     type Claim {\n  id: ID!\n  title: String\n  seen: Boolean\n}\n\
     \n\
     type Ticket {\n  ticketId: ID!\n  org: String\n  title: String\n  _version: Int\n  \
     _deleted: Boolean\n  _lastChangedAt: Float\n}\n\
     \n\
     type Query {\n  getClaim(id: ID!): Claim\n  \
     listClaims(limit: Int, nextToken: String): ClaimPage\n  \
     syncTickets(lastSync: Float, limit: Int): TicketPage\n}\n\
     \n\
     type TicketPage {\n  items: [TicketChange]\n  nextToken: String\n  startedAt: Float\n}\n\
     \n\
     type TicketChange {\n  ticketId: ID!\n  org: String\n  title: String\n  ds_pk: String\n  \
     _deleted: Boolean\n}\n\
     \n\
     type ClaimPage {\n  items: [Claim]\n  nextToken: String\n  scannedCount: Int\n}\n\
     \n\
     type Mutation {\n  \
     claim(id: ID!, title: String!): Claim\n  \
     claimIgnoring(id: ID!, title: String!): Claim\n  \
     release(id: ID!, title: String!): Claim\n  \
     fileTicket(ticketId: ID!, org: String!, title: String!): Ticket\n  \
     fileTicketPartitioned(ticketId: ID!, org: String!, title: String!): Ticket\n  \
     dropTicket(ticketId: ID!, org: String!, expectedVersion: Int!): Ticket\n  \
     dropTicketRetained(ticketId: ID!, org: String!, expectedVersion: Int!): Ticket\n}\n";

/// The class AppSync reports a write the TABLE refused under: the service the call was made to
/// and the class of the exception its client raised.
const CONDITION_REFUSED: &str = "DynamoDB:ConditionalCheckFailedException";

/// RULE: a write whose condition did not hold reads as a success exactly when the stored row is
/// the row the write would have left.
#[tokio::test]
async fn a_failed_condition_reads_as_success_only_when_the_stored_row_is_the_one_asked_for() {
    let suite = setup("absorbed").await;

    /// One case of the walk: what it exercises, the mutation it drives and its arguments,
    /// whether the answer carries an error, and what the table holds for the key afterwards.
    struct Case<'a> {
        case: &'a str,
        field: &'a str,
        variables: Value,
        refused: bool,
        held_title: Option<&'a str>,
    }
    // The claims the cases are made against: one taken, and one the table never held.
    let taken = "claim-taken";
    let ignored = "claim-ignored";
    let absent = "claim-absent";
    for id in [taken, ignored] {
        let body = mutated(&suite, "seeding", "claim", json!({"id": id, "title": "gold"})).await;
        assert!(
            errors(&body).is_empty(),
            "seeding {id:?}: the write that claims a free key carries no errors, got {body}"
        );
    }
    // One attribute of the second claim is written OUTSIDE the resolver, so the stored row
    // differs from what the write carries by exactly that attribute — which is the one the
    // condition of `claimIgnoring` leaves out of the comparison.
    dynamodb(
        &suite.router,
        "UpdateItem",
        json!({
            "TableName": CLAIMS_TABLE,
            "Key": {CLAIM_KEY: {"S": ignored}},
            "UpdateExpression": "SET #s = :s",
            "ExpressionAttributeNames": {"#s": "seen"},
            "ExpressionAttributeValues": {":s": {"BOOL": true}},
        }),
    )
    .await;

    let cases = vec![
        Case {
            case: "the identical repeat of a claim the key already holds",
            field: "claim",
            variables: json!({"id": taken, "title": "gold"}),
            refused: false,
            held_title: Some("gold"),
        },
        Case {
            case: "a repeat that would write another value",
            field: "claim",
            variables: json!({"id": taken, "title": "silver"}),
            refused: true,
            held_title: Some("gold"),
        },
        Case {
            case: "a repeat whose stored row differs only outside the comparison",
            field: "claimIgnoring",
            variables: json!({"id": ignored, "title": "gold"}),
            refused: false,
            held_title: Some("gold"),
        },
        Case {
            case: "that same row compared in full",
            field: "claim",
            variables: json!({"id": ignored, "title": "gold"}),
            refused: true,
            held_title: Some("gold"),
        },
        Case {
            case: "the conditional delete of a key holding nothing",
            field: "release",
            variables: json!({"id": absent, "title": "gold"}),
            refused: true,
            held_title: None,
        },
        Case {
            case: "the conditional delete of a row the condition does not hold for",
            field: "release",
            variables: json!({"id": taken, "title": "silver"}),
            refused: true,
            held_title: Some("gold"),
        },
        Case {
            case: "the conditional delete of a row the condition holds for",
            field: "release",
            variables: json!({"id": taken, "title": "gold"}),
            refused: false,
            held_title: None,
        },
    ];
    for case in &cases {
        let what = case.case;
        let body = mutated(&suite, what, case.field, case.variables.clone()).await;
        let reported = errors(&body);
        if case.refused {
            assert_eq!(
                reported.len(),
                1,
                "case {what:?}: expected the refusal the table answered, got {body}"
            );
            assert_eq!(
                reported[0]["errorType"].as_str(),
                Some(CONDITION_REFUSED),
                "case {what:?}: expected the class {CONDITION_REFUSED:?}, got {body}"
            );
        } else {
            assert!(
                reported.is_empty(),
                "case {what:?}: expected the work already done to read as a success, got {body}"
            );
        }
        let id = case.variables["id"].as_str().unwrap_or_default();
        let held = stored(&suite.router, CLAIMS_TABLE, json!({CLAIM_KEY: {"S": id}})).await;
        match case.held_title {
            Some(title) => assert_eq!(
                held["title"]["S"].as_str(),
                Some(title),
                "case {what:?}: expected the table to still hold {title:?}, got {held}"
            ),
            None => assert!(
                held.is_null(),
                "case {what:?}: expected the key to hold nothing, got {held}"
            ),
        }
    }

    // The success a failed condition was absorbed into ANSWERS the row the table holds — the
    // attribute the write did not carry among them — which is what a caller retrying an
    // idempotent claim reads.
    let body = mutated(
        &suite,
        "the answer of an absorbed repeat",
        "claimIgnoring",
        json!({"id": ignored, "title": "gold"}),
    )
    .await;
    assert_eq!(
        body["data"]["claimIgnoring"],
        json!({"id": ignored, "title": "gold", "seen": true}),
        "the absorbed repeat answers the row the table holds, got {body}"
    );
}

/// RULE: a delta sync that states the moment the caller last synced at reads the CHANGES out of
/// the log, narrowed to the partition it names.
#[tokio::test]
async fn a_delta_sync_reads_the_changes_out_of_the_log() {
    let suite = setup("synced").await;
    // Two changes under two partitions: one logged under the partition the write names, one
    // under the base table's own.
    for (field, ticket) in [
        ("fileTicketPartitioned", "t-synced"),
        ("fileTicket", "t-elsewhere"),
    ] {
        let filed = mutated(
            &suite,
            field,
            field,
            json!({"ticketId": ticket, "org": CUSTOM_PARTITION, "title": "first"}),
        )
        .await;
        assert!(
            errors(&filed).is_empty(),
            "seeding {ticket:?}: the write carries no errors, got {filed}"
        );
    }
    let document = "query Q($lastSync: Float) { syncTickets(lastSync: $lastSync) \
         { items { ticketId ds_pk } startedAt } }";
    let (status, body) = post_graphql(
        "a sync of the changes since the epoch",
        &suite.api,
        &json!({"query": document, "variables": {"lastSync": 1}}),
        &[("x-api-key", suite.api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "a GraphQL request is answered 200, got {status} and {body}"
    );
    assert!(
        errors(&body).is_empty(),
        "a sync carries no errors, got {body}"
    );
    let page = &body["data"]["syncTickets"];
    let read: Vec<String> = page["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| item["ticketId"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        read,
        vec!["t-synced".to_string()],
        "expected the page to carry the changes of the partition the sync names, got {body}"
    );
    // The rows came from the LOG rather than from the base table, which holds no such attribute,
    // and the record sits under the partition the write sharded its log by.
    let partition = page["items"][0]["ds_pk"].as_str().unwrap_or_default();
    assert!(
        partition.starts_with(&format!("{TICKETS_TABLE}:"))
            && partition.ends_with(&format!(":{CUSTOM_PARTITION}")),
        "expected the page to be read out of the log, got {body}"
    );
    assert!(
        page["startedAt"].as_f64().unwrap_or_default() > 0.0,
        "expected the moment the sync started, got {body}"
    );
}

/// RULE: the row a versioned delete leaves in the base table is kept for the window the data
/// source states, and a window of no minutes keeps it for no time at all.
#[tokio::test]
async fn a_versioned_delete_keeps_the_base_row_only_for_the_window_configured() {
    let suite = setup("retention").await;

    /// One case: what it exercises, the delete it drives, and whether the base table still holds
    /// the row afterwards.
    struct Case<'a> {
        case: &'a str,
        field: &'a str,
        ticket: &'a str,
        retained: bool,
    }
    let cases = [
        Case {
            case: "a data source retaining the row for no minutes",
            field: "dropTicket",
            ticket: "t-purged",
            retained: false,
        },
        Case {
            case: "a data source retaining it for a window of minutes",
            field: "dropTicketRetained",
            ticket: "t-kept",
            retained: true,
        },
    ];
    for case in &cases {
        let what = case.case;
        let filed = mutated(
            &suite,
            what,
            "fileTicket",
            json!({"ticketId": case.ticket, "org": CUSTOM_PARTITION, "title": "first"}),
        )
        .await;
        assert!(
            errors(&filed).is_empty(),
            "case {what:?}: the write that creates the ticket carries no errors, got {filed}"
        );
        let dropped = mutated(
            &suite,
            what,
            case.field,
            json!({"ticketId": case.ticket, "org": CUSTOM_PARTITION, "expectedVersion": 1}),
        )
        .await;
        assert!(
            errors(&dropped).is_empty(),
            "case {what:?}: the delete of the row the caller read carries no errors, got \
             {dropped}"
        );
        let held = stored(&suite.router, TICKETS_TABLE, ticket_key(case.ticket)).await;
        if case.retained {
            assert_eq!(
                held["_deleted"]["BOOL"].as_bool(),
                Some(true),
                "case {what:?}: expected the tombstone to stay in the base table, got {held}"
            );
            assert_eq!(
                held["_version"]["N"].as_str(),
                Some("2"),
                "case {what:?}: expected the tombstone at the next version, got {held}"
            );
            let reaped: i64 = held["_ttl"]["N"]
                .as_str()
                .and_then(|at| at.parse().ok())
                .unwrap_or_default();
            let changed: i64 = held["_lastChangedAt"]["N"]
                .as_str()
                .and_then(|at| at.parse().ok())
                .unwrap_or_default();
            assert_eq!(
                reaped,
                changed / 1_000 + RETENTION_MINUTES * 60,
                "case {what:?}: expected the reaping marker a window past the change, got {held}"
            );
        } else {
            assert!(
                held.is_null(),
                "case {what:?}: expected the base row to be removed outright, got {held}"
            );
        }
        // Either way the CHANGE is in the log, marked as the removal it was, so a client that
        // syncs its copy observes the deletion.
        let logged = log_records(&suite.router, case.ticket).await;
        assert!(
            logged
                .iter()
                .any(|record| record["_deleted"]["BOOL"].as_bool() == Some(true)),
            "case {what:?}: expected the removal to be logged, got {logged:?}"
        );
    }
}

/// RULE: every accepted write of a versioned data source appends one record to the delta sync
/// table, keyed by the base table, the day of the change and the value the write shards its log
/// by, with the index attributes only where the write asks for them.
#[tokio::test]
async fn every_accepted_write_appends_one_record_to_the_delta_log() {
    let suite = setup("logged").await;

    /// One case: what it exercises, the mutation it drives, the ticket it writes, the value the
    /// write shards its log by — where it shards it at all — and whether it carries the index
    /// attributes.
    struct Case<'a> {
        case: &'a str,
        field: &'a str,
        ticket: &'a str,
        shard: Option<&'a str>,
        indexed: bool,
    }
    let cases = [
        Case {
            case: "a write sharding its log by nothing",
            field: "fileTicket",
            ticket: "t-plain",
            shard: None,
            indexed: false,
        },
        Case {
            case: "a write sharding its log by one attribute of the item, asking for the index \
                   attributes",
            field: "fileTicketPartitioned",
            ticket: "t-partitioned",
            shard: Some(CUSTOM_PARTITION),
            indexed: true,
        },
    ];
    for case in &cases {
        let what = case.case;
        let filed = mutated(
            &suite,
            what,
            case.field,
            json!({"ticketId": case.ticket, "org": CUSTOM_PARTITION, "title": "first"}),
        )
        .await;
        assert!(
            errors(&filed).is_empty(),
            "case {what:?}: the write carries no errors, got {filed}"
        );
        let logged = log_records(&suite.router, case.ticket).await;
        assert_eq!(
            logged.len(),
            1,
            "case {what:?}: expected one record per change, got {logged:?}"
        );
        let record = &logged[0];
        // The day and the time of day the record's keys are written from are the moment the
        // change itself carries, so the texts are asserted in full rather than by their shape.
        let (day, time) = stamped_at(record);
        let partition = match case.shard {
            Some(shard) => format!("{TICKETS_TABLE}:{day}:{shard}"),
            None => format!("{TICKETS_TABLE}:{day}"),
        };
        assert_eq!(
            record[LOG_PARTITION_KEY]["S"].as_str(),
            Some(partition.as_str()),
            "case {what:?}: expected the record under the partition {partition:?}, got {record}"
        );
        // Its sort key names the time of day, the rest of the changed item's KEY — innermost
        // first, so the base table's sort key before its partition key — and the version the
        // change made. The value the record's own partition already carries is not written
        // again.
        let within = match case.shard {
            Some(_) => format!("{time}:{}:1", case.ticket),
            None => format!("{time}:{CUSTOM_PARTITION}:{}:1", case.ticket),
        };
        assert_eq!(
            record[LOG_SORT_KEY]["S"].as_str(),
            Some(within.as_str()),
            "case {what:?}: expected the sort key {within:?}, got {record}"
        );
        assert_eq!(
            record["title"]["S"].as_str(),
            Some("first"),
            "case {what:?}: expected the record to carry the row the change left, got {record}"
        );
        assert_eq!(
            record.get("gsi_ds_pk").is_some(),
            case.indexed,
            "case {what:?}: expected the index attributes to be {}, got {record}",
            case.indexed
        );
        if case.indexed {
            // The index holds the whole day under ONE partition, and names the whole key of the
            // changed item as one part of its sort key.
            let indexed_partition = format!("{TICKETS_TABLE}:{day}");
            assert_eq!(
                record["gsi_ds_pk"]["S"].as_str(),
                Some(indexed_partition.as_str()),
                "case {what:?}: expected the index partition {indexed_partition:?}, got {record}"
            );
            let indexed_within = format!("{time}:{}#{CUSTOM_PARTITION}:1", case.ticket);
            assert_eq!(
                record["gsi_ds_sk"]["S"].as_str(),
                Some(indexed_within.as_str()),
                "case {what:?}: expected the index sort key {indexed_within:?}, got {record}"
            );
        }
    }
    // A data source that keeps no versions logs nothing: the claims of the other table are
    // written through such a data source, and the log holds no record of them.
    let claimed = mutated(
        &suite,
        "a write through a data source keeping no versions",
        "claim",
        json!({"id": "claim-unlogged", "title": "gold"}),
    )
    .await;
    assert!(
        errors(&claimed).is_empty(),
        "the plain claim carries no errors, got {claimed}"
    );
    let logged = log_records(&suite.router, "claim-unlogged").await;
    assert!(
        logged.is_empty(),
        "a data source keeping no versions logs nothing, got {logged:?}"
    );
}

/// RULE: the cursor a selection reports is opaque — it renders nothing the table holds — and it
/// continues the selection from where the page before it stopped; a value this endpoint did not
/// mint continues nothing.
#[tokio::test]
async fn a_pages_cursor_renders_nothing_stored_and_continues_the_selection() {
    let suite = setup("paged").await;
    // The claims the pages are read over: enough that the selection stops several times.
    let seeded = ["claim-cobalt", "claim-amber", "claim-saffron"];
    for id in seeded {
        let body = mutated(&suite, "seeding", "claim", json!({"id": id, "title": "gold"})).await;
        assert!(
            errors(&body).is_empty(),
            "seeding {id:?}: the write carries no errors, got {body}"
        );
    }

    let document = "query Q($limit: Int, $nextToken: String) \
         { listClaims(limit: $limit, nextToken: $nextToken) { items { id } nextToken } }";
    let mut token: Option<String> = None;
    let mut read: Vec<String> = Vec::new();
    // One page per seeded claim at most, and the walk stops as soon as a page reports no
    // cursor: what is asserted is what the pages carry, never how many requests it takes.
    for page in 0..seeded.len() {
        let case = format!("page {page}");
        let variables = match &token {
            Some(token) => json!({"limit": 1, "nextToken": token}),
            None => json!({"limit": 1}),
        };
        let (status, body) = post_graphql(
            &case,
            &suite.api,
            &json!({"query": document, "variables": variables}),
            &[("x-api-key", suite.api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a GraphQL request is answered 200, got {status} and {body}"
        );
        assert!(
            errors(&body).is_empty(),
            "case {case:?}: a page carries no errors, got {body}"
        );
        let answered = &body["data"]["listClaims"];
        for item in answered["items"].as_array().cloned().unwrap_or_default() {
            read.push(item["id"].as_str().unwrap_or_default().to_string());
        }
        let cursor = answered["nextToken"].as_str().map(str::to_string);
        if let Some(cursor) = cursor.as_deref() {
            for id in seeded {
                assert!(
                    !cursor.contains(id) && !cursor.contains(&encoded(id)),
                    "case {case:?}: the cursor {cursor:?} renders the stored key {id:?}"
                );
            }
        }
        token = cursor;
        if token.is_none() {
            break;
        }
    }
    read.sort();
    let mut expected: Vec<String> = seeded.iter().map(|id| (*id).to_string()).collect();
    expected.sort();
    assert_eq!(
        read, expected,
        "the pages together cover the table, got {read:?}"
    );

    // A value this endpoint did not mint continues nothing, and the selection says so rather
    // than starting again from the beginning.
    let (status, body) = post_graphql(
        "a cursor this endpoint never minted",
        &suite.api,
        &json!({
            "query": document,
            "variables": {"limit": 1, "nextToken": "eyJpZCI6eyJTIjoiY2xhaW0tY29iYWx0In19"},
        }),
        &[("x-api-key", suite.api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case a forged cursor: a GraphQL request is answered 200, got {status} and {body}"
    );
    assert_eq!(
        errors(&body).len(),
        1,
        "case a forged cursor: expected the selection to be refused, got {body}"
    );
}

/// The day and the time of day one record's keys are written from: the moment the change the
/// record logs was made at, which the record carries itself.
fn stamped_at(record: &Value) -> (String, String) {
    let changed_at: i64 = record["_lastChangedAt"]["N"]
        .as_str()
        .and_then(|at| at.parse().ok())
        .unwrap_or_else(|| panic!("a record carries the moment of its change, got {record}"));
    let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(changed_at)
        .unwrap_or_else(|| panic!("the moment of a change is a point in time, got {changed_at}"));
    (
        at.format("%Y-%m-%d").to_string(),
        at.format("%H:%M:%S%.3f").to_string(),
    )
}

/// The base64url rendering of `text`, which is what a cursor that rendered the stored key would
/// have carried it as.
fn encoded(text: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
}

/// The key the base table addresses one ticket by.
fn ticket_key(ticket: &str) -> Value {
    json!({
        TICKET_PARTITION_KEY: {"S": ticket},
        TICKET_SORT_KEY: {"S": CUSTOM_PARTITION},
    })
}

/// Drive one mutation of `field` and answer the document the endpoint served.
async fn mutated(suite: &Suite, case: &str, field: &str, variables: Value) -> Value {
    let document = match field {
        "claim" | "claimIgnoring" => format!(
            "mutation M($id: ID!, $title: String!) {{ {field}(id: $id, title: $title) \
             {{ id title seen }} }}"
        ),
        "release" => format!(
            "mutation M($id: ID!, $title: String!) {{ {field}(id: $id, title: $title) \
             {{ id title }} }}"
        ),
        "fileTicket" | "fileTicketPartitioned" => format!(
            "mutation M($ticketId: ID!, $org: String!, $title: String!) \
             {{ {field}(ticketId: $ticketId, org: $org, title: $title) \
             {{ ticketId org title _version }} }}"
        ),
        _ => format!(
            "mutation M($ticketId: ID!, $org: String!, $expectedVersion: Int!) \
             {{ {field}(ticketId: $ticketId, org: $org, expectedVersion: $expectedVersion) \
             {{ ticketId org _version _deleted _lastChangedAt }} }}"
        ),
    };
    let (status, body) = post_graphql(
        case,
        &suite.api,
        &json!({"query": document, "variables": variables}),
        &[("x-api-key", suite.api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a GraphQL request is answered 200, got {status} and {body}"
    );
    body
}

/// The errors one answer reports, which is the empty list for an answer that reports none.
fn errors(body: &Value) -> Vec<Value> {
    body["errors"].as_array().cloned().unwrap_or_default()
}

/// The row `table` holds for `key`, read through DynamoDB's own reader.
async fn stored(router: &MultiServiceRouter, table: &str, key: Value) -> Value {
    let read = dynamodb(
        router,
        "GetItem",
        json!({"TableName": table, "Key": key, "ConsistentRead": true}),
    )
    .await;
    read["Item"].clone()
}

/// The records the LOG holds for the item `named`, read through DynamoDB's own reader.
async fn log_records(router: &MultiServiceRouter, named: &str) -> Vec<Value> {
    let read = dynamodb(
        router,
        "Scan",
        json!({"TableName": LOG_TABLE, "ConsistentRead": true}),
    )
    .await;
    read["Items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|record| {
            record[LOG_SORT_KEY]["S"]
                .as_str()
                .is_some_and(|within| within.contains(named))
        })
        .collect()
}

/// Everything one case drives: the router the services are mounted on and the API whose socket
/// the cases POST to.
struct Suite {
    router: MultiServiceRouter,
    api: GraphqlApi,
}

/// Mount the services, create the three tables, the role and the API with its data sources and
/// resolvers, and answer what a case drives.
async fn setup(name: &str) -> Suite {
    let router = emulator();
    create_table(
        &router,
        CLAIMS_TABLE,
        &[(CLAIM_KEY, "HASH")],
    )
    .await;
    create_table(
        &router,
        TICKETS_TABLE,
        &[(TICKET_PARTITION_KEY, "HASH"), (TICKET_SORT_KEY, "RANGE")],
    )
    .await;
    create_table(
        &router,
        LOG_TABLE,
        &[(LOG_PARTITION_KEY, "HASH"), (LOG_SORT_KEY, "RANGE")],
    )
    .await;
    // Every table of the topology, so one role admits the calls of all three data sources.
    let role = create_role(&router, &format!("appsync-delta-{name}-role"), "*").await;
    let api = create_api(&router, name, &role).await;
    Suite { router, api }
}

/// A router with the services the topology spans, over ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::EmulatedService::new(engine),
    );
    router
}

/// Create one table with the key schema `keyed` states, through DynamoDB's own API, and wait
/// until that service first reports it `ACTIVE`.
///
/// `pub(crate)`: the suite that asserts the delta record's key TEXTS over a wider set of base
/// tables ([`crate::graphql_api_dynamodb_delta_log_key_texts`]) creates its own tables through
/// this, so every suite of this topology creates a table one way.
pub(crate) async fn create_table(router: &MultiServiceRouter, name: &str, keyed: &[(&str, &str)]) {
    let schema: Vec<Value> = keyed
        .iter()
        .map(|(attribute, kind)| json!({"AttributeName": attribute, "KeyType": kind}))
        .collect();
    let definitions: Vec<Value> = keyed
        .iter()
        .map(|(attribute, _)| json!({"AttributeName": attribute, "AttributeType": "S"}))
        .collect();
    let created = dynamodb(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": schema,
            "AttributeDefinitions": definitions,
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    assert!(
        created["TableDescription"]["TableArn"].is_string(),
        "setup: CreateTable({name}) must report the ARN the table is held under, got {created}"
    );
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = dynamodb(router, "DescribeTable", json!({"TableName": name})).await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "setup: the table {name} must become ACTIVE, last read {described}"
        );
        tokio::time::sleep(POLL_SPACING).await;
    }
}

/// Create the API with [`SCHEMA`], an API key, the three data sources and one resolver per field.
async fn create_api(router: &MultiServiceRouter, name: &str, role_arn: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("conditional-delta-{name}"),
            "authenticationType": "API_KEY",
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api_id = created["graphqlApi"]["apiId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(
        &created["graphqlApi"],
        "GRAPHQL",
    );
    assert!(
        graphql.starts_with(&format!("{LOOPBACK_HOST}:")),
        "uris.GRAPHQL must be published on an address this emulator serves, got {graphql:?}"
    );
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {key}");
    install_schema(router, &api_id, SCHEMA).await;
    for (source, table, versioned, retained) in [
        (CLAIMS_SOURCE, CLAIMS_TABLE, false, NO_RETENTION_MINUTES),
        (PURGING_SOURCE, TICKETS_TABLE, true, NO_RETENTION_MINUTES),
        (RETAINING_SOURCE, TICKETS_TABLE, true, RETENTION_MINUTES),
    ] {
        let mut config = json!({"tableName": table, "awsRegion": REGION});
        if versioned {
            config["versioned"] = json!(true);
            // "The Delta Sync table name" and the two windows beside it: how long the row a
            // delete leaves is stored in the data source, and how long a log entry is kept.
            config["deltaSyncConfig"] = json!({
                "baseTableTTL": retained,
                "deltaSyncTableName": LOG_TABLE,
                "deltaSyncTableTTL": RETENTION_MINUTES,
            });
        }
        let (status, answered) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/datasources"),
            Some(json!({
                "name": source,
                "type": "AMAZON_DYNAMODB",
                "serviceRoleArn": role_arn,
                "dynamodbConfig": config,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateDataSource({source}) must answer 200, got {answered}"
        );
    }
    for resolver in resolvers() {
        let mut request = json!({
            "fieldName": resolver.field,
            "kind": "UNIT",
            "dataSourceName": resolver.data_source,
            "requestMappingTemplate": resolver.request,
            "responseMappingTemplate": RESPONSE_TEMPLATE,
        });
        if resolver.detects_conflicts {
            request["syncConfig"] = json!({
                "conflictDetection": "VERSION",
                "conflictHandler": "OPTIMISTIC_CONCURRENCY",
            });
        }
        let (status, answered) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{}/resolvers", resolver.type_name),
            Some(request),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for {}.{} must answer 200, got {answered}",
            resolver.type_name, resolver.field
        );
    }
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// One resolver of the suite: the field it is attached to, the data source it resolves against,
/// the request mapping template it is defined by, and whether it asks for conflict detection.
struct Resolver {
    type_name: &'static str,
    field: &'static str,
    data_source: &'static str,
    request: &'static str,
    detects_conflicts: bool,
}

/// The response half every resolver shares: a step whose data source did not answer is re-raised
/// as the error of the field, and every other step answers what the call came to.
const RESPONSE_TEMPLATE: &str = "#if($ctx.error)\n\
     $util.error($ctx.error.message, $ctx.error.type, $ctx.result)\n\
     #end\n\
     $util.toJson($ctx.result)";

/// Every resolver the suite's API carries.
fn resolvers() -> Vec<Resolver> {
    vec![
        Resolver {
            type_name: "Query",
            field: "getClaim",
            data_source: CLAIMS_SOURCE,
            request: GET_CLAIM,
            detects_conflicts: false,
        },
        Resolver {
            type_name: "Query",
            field: "listClaims",
            data_source: CLAIMS_SOURCE,
            request: LIST_CLAIMS,
            detects_conflicts: false,
        },
        Resolver {
            type_name: "Query",
            field: "syncTickets",
            data_source: PURGING_SOURCE,
            request: SYNC_TICKETS,
            detects_conflicts: false,
        },
        Resolver {
            type_name: "Mutation",
            field: "claim",
            data_source: CLAIMS_SOURCE,
            request: CLAIM,
            detects_conflicts: false,
        },
        Resolver {
            type_name: "Mutation",
            field: "claimIgnoring",
            data_source: CLAIMS_SOURCE,
            request: CLAIM_IGNORING,
            detects_conflicts: false,
        },
        Resolver {
            type_name: "Mutation",
            field: "release",
            data_source: CLAIMS_SOURCE,
            request: RELEASE,
            detects_conflicts: false,
        },
        Resolver {
            type_name: "Mutation",
            field: "fileTicket",
            data_source: PURGING_SOURCE,
            request: FILE_TICKET,
            detects_conflicts: true,
        },
        Resolver {
            type_name: "Mutation",
            field: "fileTicketPartitioned",
            data_source: PURGING_SOURCE,
            request: FILE_TICKET_PARTITIONED,
            detects_conflicts: true,
        },
        Resolver {
            type_name: "Mutation",
            field: "dropTicket",
            data_source: PURGING_SOURCE,
            request: DROP_TICKET,
            detects_conflicts: true,
        },
        Resolver {
            type_name: "Mutation",
            field: "dropTicketRetained",
            data_source: RETAINING_SOURCE,
            request: DROP_TICKET,
            detects_conflicts: true,
        },
    ]
}

/// The DELTA SYNC of the changes made after the moment the caller last synced at, under the
/// partition the base table's own writes name.
const SYNC_TICKETS: &str = r#"{
  "version": "2018-05-29",
  "operation": "Sync",
  "lastSync": $util.toJson($ctx.args.lastSync),
  "limit": $util.toJson($ctx.args.limit),
  "basePartitionKey": "ops"
}"#;

/// The selection of a page of claims: how many rows it reads, and where the page before it left
/// off. Each is rendered as the JSON of the argument the field was given, so an argument the
/// caller did not give states nothing.
const LIST_CLAIMS: &str = r#"{
  "version": "2018-05-29",
  "operation": "Scan",
  "limit": $util.toJson($ctx.args.limit),
  "nextToken": $util.toJson($ctx.args.nextToken)
}"#;

/// The read of one claim.
const GET_CLAIM: &str = r#"{
  "version": "2018-05-29",
  "operation": "GetItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)}
}"#;

/// The claim of a key the caller believes is free: the grounds of its own refusal are stated, so
/// the table refuses a key that is taken.
const CLAIM: &str = r##"{
  "version": "2018-05-29",
  "operation": "PutItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)},
  "attributeValues": {"title": $util.dynamodb.toDynamoDBJson($ctx.args.title)},
  "condition": {"expression": "attribute_not_exists(id)"}
}"##;

/// The same claim, leaving one attribute of the stored row out of the comparison a failed
/// condition is absorbed by.
const CLAIM_IGNORING: &str = r##"{
  "version": "2018-05-29",
  "operation": "PutItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)},
  "attributeValues": {"title": $util.dynamodb.toDynamoDBJson($ctx.args.title)},
  "condition": {"expression": "attribute_not_exists(id)", "equalsIgnore": ["seen"]}
}"##;

/// The delete of a claim the caller believes carries one title.
const RELEASE: &str = r##"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)},
  "condition": {
    "expression": "#t = :t",
    "expressionNames": {"#t": "title"},
    "expressionValues": {":t": $util.dynamodb.toDynamoDBJson($ctx.args.title)}
  }
}"##;

/// The write that files a ticket, naming no partition of its own.
const FILE_TICKET: &str = r#"{
  "version": "2018-05-29",
  "operation": "PutItem",
  "key": {
    "ticketId": $util.dynamodb.toDynamoDBJson($ctx.args.ticketId),
    "org": $util.dynamodb.toDynamoDBJson($ctx.args.org)
  },
  "attributeValues": {"title": $util.dynamodb.toDynamoDBJson($ctx.args.title)}
}"#;

/// The same write, naming the attribute of the item its change is logged under and asking for the
/// index attributes beside the record's own keys.
const FILE_TICKET_PARTITIONED: &str = r#"{
  "version": "2018-05-29",
  "operation": "PutItem",
  "key": {
    "ticketId": $util.dynamodb.toDynamoDBJson($ctx.args.ticketId),
    "org": $util.dynamodb.toDynamoDBJson($ctx.args.org)
  },
  "attributeValues": {"title": $util.dynamodb.toDynamoDBJson($ctx.args.title)},
  "customPartitionKey": "org",
  "populateIndexFields": true
}"#;

/// The delete of the ticket the caller read, stating the version that row carried.
const DROP_TICKET: &str = r#"{
  "version": "2018-05-29",
  "operation": "DeleteItem",
  "key": {
    "ticketId": $util.dynamodb.toDynamoDBJson($ctx.args.ticketId),
    "org": $util.dynamodb.toDynamoDBJson($ctx.args.org)
  },
  "_version": $ctx.args.expectedVersion
}"#;
