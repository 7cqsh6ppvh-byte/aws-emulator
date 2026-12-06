// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PREVIEW DATA read served from the NATIVE Data Catalog
//! (`GetEntityRecords` carrying no connection): how the entity of such a read is addressed,
//! what its records are, and how an address that names no table of the catalog is refused.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, on a router with
//! Glue beside Amazon S3 on ONE engine ([`crate::column_statistics_computation`]), because the
//! records of a catalog entity ARE the rows behind its table: what a case here stages with
//! Amazon S3's own `PutObject` is the data the read under test must report.
//!
//! The rules under test, each a table whose rows differ along what the rule generalises over
//! (the form of the name, which half of the address misses, the declared column types, the
//! cells the rows carry, how many records there are, the segment asked for, the fields
//! selected, the comparison made, the order asked for):
//!
//! 1. "This API is used to query preview data from a given connection type or from a native
//!    Amazon S3 based Glue Data Catalog": a request naming NO connection is served from the
//!    catalog itself, where the entity is one of its own tables and the records are the rows
//!    behind that table — one record per row, each member rendered in the class the column's
//!    declared type names — and the read follows the data, so a row written at the location
//!    appears in the next read.
//! 2. Such an entity is addressed by the QUALIFIED two-part name of the table, and a value
//!    that is not in that form names no table of any database: it is refused with the
//!    operation's modelled `InvalidInputException` and the sentence that states the form.
//! 3. A qualified name the catalog holds no table for — a database it holds nothing under, a
//!    database holding no such table — is the entity miss, in ONE wording whichever half of the
//!    address missed.
//! 4. One answer is one SEGMENT bounded by `Limit`, and its `NextToken` resumes exactly where
//!    that segment stopped; a token this store did not mint for THIS table's records names no
//!    position at all.
//! 5. What the request asks OF the records — the fields it selects, the records the filter
//!    selects, the order it asks for — is applied to a catalog entity's records as it is to any
//!    other source's.
//! 6. A table whose location holds nothing to read previews NO records rather than refusing,
//!    while a table whose data is there and could not be read reports that failure.
//!
//! The expected sentences are written out here as literals rather than read from the service's
//! own constants, so this suite pins them instead of restating them.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::column_statistics_computation::{
    bucket_of, emulator_with_s3, stage_objects, store_table, text_descriptor,
};
use crate::wire::{call, error_code, error_message, ok};

/// How many segments a walk over a table's records takes before this suite gives up: far more
/// than any case here needs, so a walk that would not end fails the test instead of running on.
const SEGMENT_CEILING: usize = 32;

/// The sentence a read served from the catalog refuses an `EntityName` that is not the
/// qualified name of a table with. Written out, fixed text and all: it names the FORM such a
/// name is written in and nothing of the value the request sent.
const INVALID_ENTITY_NAME: &str =
    "Invalid entityName, please provide \"DatabaseName\".\"TableName\" as entityName.";

/// The sentence the same read refuses a qualified name the catalog holds no table for with:
/// ONE wording whichever half of the address missed, naming nothing of the request.
const ENTITY_NOT_FOUND: &str = "Entity Not Found. Please check that the table exists and you \
                                have permission to access it. For cross-account access, please \
                                set up a Lake Formation Resource link: Entity Not Found";

/// The sentence the same read reports a table whose data is there and could not be read with.
const DATA_NOT_READ: &str = "Unable to read the data behind the table the entityName names.";

/// The sentence a continuation token this store did not mint for the set being paged earns.
const INVALID_TOKEN: &str = "Invalid pagination token.";

/// The input format of a table whose objects are LINES OF TEXT, which is the layout the
/// catalog's own readings of a table's data take.
const TEXT_INPUT_FORMAT: &str = "org.apache.hadoop.mapred.TextInputFormat";

/// The columns the staged tables below declare, and the type each is declared with in Hive
/// type syntax (`Column$Type`): one column per class a cell is rendered in.
const COLUMNS: &[(&str, &str)] = &[
    ("id", "string"),
    ("total", "bigint"),
    ("rate", "double"),
    ("open", "boolean"),
    ("city", "string"),
];

/// Stage a database holding a table of [`COLUMNS`] whose data is `objects`, under the one name
/// that is the database, the table and the bucket at once — so a case names one thing.
async fn given_entity(router: &MultiServiceRouter, name: &str, objects: &[(&str, &str)]) {
    stage_objects(router, &bucket_of(name), objects).await;
    store_table(
        router,
        name,
        name,
        COLUMNS,
        text_descriptor(name, json!({ "field.delim": "," }), json!({})),
    )
    .await;
}

/// The qualified name that addresses the table [`given_entity`] stored, in the form the service
/// states (`"DatabaseName"."TableName"`).
fn qualified(name: &str) -> String {
    format!("\"{name}\".\"{name}\"")
}

/// Read one segment of a catalog entity's records, with the members `extra` adds to the
/// request. The connection is deliberately absent: that is what asks the catalog itself.
async fn read_records(
    router: &MultiServiceRouter,
    entity: &str,
    limit: u32,
    extra: Value,
) -> (u16, Value) {
    let mut body = json!({ "EntityName": entity, "Limit": limit });
    if let Some(members) = extra.as_object() {
        for (member, value) in members {
            body[member] = value.clone();
        }
    }
    call(router, "GetEntityRecords", &body).await
}

/// The records an answer reports, taking an answer carrying no `Records` as one reporting none.
fn records_of(answered: &Value) -> Vec<Value> {
    answered
        .get("Records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `id` of every record an answer reports, in the order it reported them.
fn ids_of(answered: &Value) -> Vec<String> {
    records_of(answered)
        .iter()
        .map(|record| {
            record
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Rule 1: the records of a catalog entity are the ROWS behind its table, each rendered in the
/// class its column's declared type names, and the read follows the data.
#[tokio::test]
async fn the_records_of_a_catalog_entity_are_the_rows_of_its_table() {
    let (router, _engine) = emulator_with_s3();
    given_entity(
        &router,
        "preview",
        &[
            ("rows-1.csv", "a-1,120,1.5,true,Rome\na-2,80,0.5,false,Oslo\n"),
            // A cell holding no text, and one holding the layout's own null marker, are both
            // cells the row holds no value for.
            ("rows-2.csv", "a-3,9007199254740993,2.25,TRUE,Paris\na-4,,,,\\N\n"),
        ],
    )
    .await;

    // Both forms of the qualified name address the same table: quoting a half is what lets it
    // carry the separator, not what makes it a name.
    for (case, entity) in [
        ("both halves quoted", qualified("preview")),
        ("neither half quoted", "preview.preview".to_string()),
    ] {
        let (status, answered) = read_records(&router, &entity, 10, json!({})).await;
        assert_eq!(
            status, 200,
            "case {case}: a read of the catalog's own table must be served, got {status} with \
             {answered}"
        );
        let mut reported = records_of(&answered);
        reported.sort_by_key(|record| {
            record
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        });
        assert_eq!(
            reported,
            vec![
                json!({ "id": "a-1", "total": 120, "rate": 1.5, "open": true, "city": "Rome" }),
                json!({ "id": "a-2", "total": 80, "rate": 0.5, "open": false, "city": "Oslo" }),
                json!({
                    "id": "a-3",
                    "total": 9_007_199_254_740_993_i64,
                    "rate": 2.25,
                    "open": true,
                    "city": "Paris",
                }),
                // Every declared column is a member of the record; one the row holds no value
                // for carries none.
                json!({
                    "id": "a-4",
                    "total": null,
                    "rate": null,
                    "open": null,
                    "city": null,
                }),
            ],
            "case {case}: the records must be the rows of the table, got {answered}"
        );
        assert!(
            answered.get("NextToken").is_none(),
            "case {case}: a segment that reached the end of the table carries no NextToken, got \
             {answered}"
        );
    }

    // The read FOLLOWS the data: a row written at the location is reported by the next read.
    crate::wire::s3_client(&router)
        .put_object()
        .bucket(bucket_of("preview"))
        .key("data/rows-3.csv")
        .body(aws_sdk_s3::primitives::ByteStream::from(
            b"a-5,10,0.1,false,Lima\n".to_vec(),
        ))
        .send()
        .await
        .unwrap_or_else(|error| panic!("the further object must be stored, got {error:?}"));
    let (status, after_write) = read_records(&router, &qualified("preview"), 10, json!({})).await;
    assert_eq!(
        status, 200,
        "the read after the write must be served, got {status} with {after_write}"
    );
    let mut reported = ids_of(&after_write);
    reported.sort();
    assert_eq!(
        reported,
        vec![
            "a-1".to_string(),
            "a-2".to_string(),
            "a-3".to_string(),
            "a-4".to_string(),
            "a-5".to_string(),
        ],
        "a row written at the location must be reported, got {after_write}"
    );
}

/// Rule 2: an `EntityName` that is not the qualified name of a table names no table of any
/// database, and is refused with the class and the sentence that state the form.
#[tokio::test]
async fn an_entity_name_that_is_not_a_qualified_pair_is_refused() {
    let (router, _engine) = emulator_with_s3();
    given_entity(&router, "qualified", &[("rows.csv", "a-1,1,1.0,true,Rome\n")]).await;

    for (case, entity) in [
        ("one half alone", "orders".to_string()),
        ("one quoted half alone", "\"orders\"".to_string()),
        ("three halves", "catalog.sales.orders".to_string()),
        ("a database naming nothing", ".orders".to_string()),
        ("a table naming nothing", "sales.".to_string()),
        ("a separator alone", ".".to_string()),
        ("a quote that never closes", "\"sales.orders".to_string()),
        (
            "text past the second half",
            "\"sales\".\"orders\"extra".to_string(),
        ),
        (
            "an ARN of the table",
            "arn:aws:glue:us-east-1:000000000000:table/sales/orders".to_string(),
        ),
        ("a name spelled with a slash", "sales/orders".to_string()),
    ] {
        let (status, refused) = read_records(&router, &entity, 5, json!({})).await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("InvalidInputException"),
            "case {case}: expected InvalidInputException, got {} in {refused}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            INVALID_ENTITY_NAME,
            "case {case}: expected the sentence that states the form, got {refused}"
        );
    }

    // The other side of the rule: a value that IS a qualified pair gets past the form check,
    // whichever half is quoted — what it earns then is decided by what the catalog holds.
    for (case, entity) in [
        ("both halves quoted", "\"qualified\".\"qualified\"".to_string()),
        ("neither half quoted", "qualified.qualified".to_string()),
        ("only the database quoted", "\"qualified\".qualified".to_string()),
        ("only the table quoted", "qualified.\"qualified\"".to_string()),
        (
            "halves spelled in another casing, which the catalog folds",
            "QUALIFIED.QUALIFIED".to_string(),
        ),
    ] {
        let (status, answered) = read_records(&router, &entity, 5, json!({})).await;
        assert_eq!(
            status, 200,
            "case {case}: a qualified name of a stored table must be served, got {status} with \
             {answered}"
        );
        assert_eq!(
            ids_of(&answered),
            vec!["a-1".to_string()],
            "case {case}: the row behind the table must be reported, got {answered}"
        );
    }
}

/// Rule 3: a qualified name the catalog holds no table for is the entity miss, in one wording
/// whichever half of the address missed.
#[tokio::test]
async fn a_qualified_name_the_catalog_holds_no_table_for_is_the_entity_miss() {
    let (router, _engine) = emulator_with_s3();
    given_entity(&router, "held", &[("rows.csv", "a-1,1,1.0,true,Rome\n")]).await;

    for (case, entity) in [
        ("a database the catalog holds nothing under", "\"never-created\".\"orders\""),
        ("a database that is there and a table that is not", "\"held\".\"never-created\""),
        ("a table of another database's name", "\"orders\".\"held\""),
        (
            "a quoted half carrying the separator, which names one absent table",
            "\"held\".\"held.2024\"",
        ),
    ] {
        let (status, refused) = read_records(&router, entity, 5, json!({})).await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("EntityNotFoundException"),
            "case {case}: expected EntityNotFoundException, got {} in {refused}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            ENTITY_NOT_FOUND,
            "case {case}: expected the entity miss, got {refused}"
        );
    }

    // And the table that IS there is still served, so the refusals above are misses and not a
    // broken lookup.
    let (status, served) = read_records(&router, &qualified("held"), 5, json!({})).await;
    assert_eq!(
        status, 200,
        "the stored table must still be read, got {status} with {served}"
    );
    assert_eq!(
        ids_of(&served),
        vec!["a-1".to_string()],
        "the row the table holds must be reported, got {served}"
    );
}

/// Rule 4: one answer is one segment bounded by `Limit`, resumed by its own `NextToken`.
#[tokio::test]
async fn segments_of_a_catalog_entity_are_bounded_and_resumed_by_their_token() {
    let (router, _engine) = emulator_with_s3();
    given_entity(
        &router,
        "paged",
        &[
            ("rows-1.csv", "a-1,1,1.0,true,Rome\na-2,2,2.0,true,Oslo\n"),
            (
                "rows-2.csv",
                "a-3,3,3.0,true,Paris\na-4,4,4.0,true,Lima\na-5,5,5.0,true,Kyiv\n",
            ),
        ],
    )
    .await;
    let held = vec![
        "a-1".to_string(),
        "a-2".to_string(),
        "a-3".to_string(),
        "a-4".to_string(),
        "a-5".to_string(),
    ];

    for limit in [1_u32, 2, 3, 5, 10] {
        let mut reported: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        for segment in 1..=SEGMENT_CEILING {
            let extra = match &token {
                Some(token) => json!({ "NextToken": token }),
                None => json!({}),
            };
            let (status, answered) =
                read_records(&router, &qualified("paged"), limit, extra).await;
            assert_eq!(
                status, 200,
                "case limit {limit}: segment {segment} must be served, got {status} with \
                 {answered}"
            );
            let ids = ids_of(&answered);
            assert!(
                ids.len() <= limit as usize,
                "case limit {limit}: segment {segment} must carry at most {limit} records, got \
                 {answered}"
            );
            reported.extend(ids);
            match answered.get("NextToken").and_then(Value::as_str) {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
            assert!(
                segment < SEGMENT_CEILING,
                "case limit {limit}: the walk must end inside {SEGMENT_CEILING} segments"
            );
        }
        reported.sort();
        assert_eq!(
            reported, held,
            "case limit {limit}: the segments together must report every record once"
        );
    }

    // A value this store did not mint for THIS table's records names no position.
    given_entity(&router, "other", &[("rows.csv", "b-1,1,1.0,true,Rome\nb-2,2,2.0,true,Oslo\n")])
        .await;
    let (_, other) = read_records(&router, &qualified("other"), 1, json!({})).await;
    let other_token = other
        .get("NextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the first segment of two records carries a token, got {other}"))
        .to_string();
    for (case, token) in [
        ("a token minted for another table", other_token),
        ("a position a caller spelled", "2".to_string()),
        (
            "a value this store minted nothing for",
            "AAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        ),
    ] {
        let (status, refused) = read_records(
            &router,
            &qualified("paged"),
            2,
            json!({ "NextToken": token }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("InvalidInputException"),
            "case {case}: expected InvalidInputException, got {} in {refused}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            INVALID_TOKEN,
            "case {case}: expected the token refusal, got {refused}"
        );
    }
}

/// Rule 5: what the request asks OF the records is applied to a catalog entity's records.
#[tokio::test]
async fn what_the_request_asks_of_the_records_is_applied_to_a_catalog_entity() {
    let (router, _engine) = emulator_with_s3();
    given_entity(
        &router,
        "asked",
        &[(
            "rows.csv",
            "a-1,120,1.5,true,Rome\na-2,80,0.5,false,Oslo\na-3,250,2.25,true,Paris\n",
        )],
    )
    .await;

    for (case, selected, expected) in [
        ("one field", vec!["id"], json!({ "id": "a-1" })),
        (
            "two fields, in the order asked for",
            vec!["total", "id"],
            json!({ "total": 120, "id": "a-1" }),
        ),
        (
            "a field the table declares no column for",
            vec!["id", "never-declared"],
            json!({ "id": "a-1" }),
        ),
    ] {
        let (status, answered) = read_records(
            &router,
            &qualified("asked"),
            1,
            json!({ "SelectedFields": selected }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: expected 200, got {status} with {answered}"
        );
        assert_eq!(
            records_of(&answered),
            vec![expected],
            "case {case}: the record must carry exactly the fields selected, got {answered}"
        );
    }

    for (predicate, expected) in [
        ("city = 'Rome'", vec!["a-1"]),
        ("total > 100", vec!["a-1", "a-3"]),
        ("rate <= 0.5", vec!["a-2"]),
        ("open = FALSE", vec!["a-2"]),
        ("total BETWEEN 100 AND 200", vec!["a-1"]),
        ("city LIKE 'P%'", vec!["a-3"]),
        ("city = 'Lisbon'", vec![]),
    ] {
        let (status, answered) = read_records(
            &router,
            &qualified("asked"),
            10,
            json!({ "FilterPredicate": predicate }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {predicate}: expected 200, got {status} with {answered}"
        );
        let mut reported = ids_of(&answered);
        reported.sort();
        assert_eq!(
            reported,
            expected
                .iter()
                .map(|id| (*id).to_string())
                .collect::<Vec<String>>(),
            "case {predicate}: expected the records the predicate selects, got {answered}"
        );
    }

    for (case, order_by, expected) in [
        ("a number ascending", "total", vec!["a-2", "a-1", "a-3"]),
        ("a number descending", "total DESC", vec!["a-3", "a-1", "a-2"]),
        ("text ascending", "city", vec!["a-2", "a-3", "a-1"]),
    ] {
        let (status, answered) = read_records(
            &router,
            &qualified("asked"),
            10,
            json!({ "OrderBy": order_by }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: expected 200, got {status} with {answered}"
        );
        assert_eq!(
            ids_of(&answered),
            expected
                .iter()
                .map(|id| (*id).to_string())
                .collect::<Vec<String>>(),
            "case {case}: expected the records ordered by {order_by}, got {answered}"
        );
    }

    // A value that is no filter and one that is no ordering are refused whatever the table
    // holds, as they are for every other source.
    for (case, extra) in [
        (
            "text that is no expression",
            json!({ "FilterPredicate": "this is not a filter" }),
        ),
        ("a key that names no field", json!({ "OrderBy": "1 + 1" })),
    ] {
        let (status, refused) = read_records(&router, &qualified("asked"), 10, extra).await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("InvalidInputException"),
            "case {case}: expected InvalidInputException, got {} in {refused}",
            error_code(&refused)
        );
    }
}

/// Rule 6: a table whose location holds nothing to read previews no records, while one whose
/// data is there and could not be read reports that failure.
#[tokio::test]
async fn a_catalog_entity_with_no_data_previews_no_records() {
    for (case, descriptor) in [
        (
            "a location whose prefix holds no object",
            text_descriptor("empty", json!({ "field.delim": "," }), json!({})),
        ),
        (
            "a table that states no location at all",
            json!({ "InputFormat": TEXT_INPUT_FORMAT }),
        ),
    ] {
        let (router, _engine) = emulator_with_s3();
        stage_objects(&router, &bucket_of("empty"), &[]).await;
        store_table(&router, "nodata", "nodata", COLUMNS, descriptor).await;
        let (status, answered) = read_records(&router, &qualified("nodata"), 10, json!({})).await;
        assert_eq!(
            status, 200,
            "case {case}: a table of no rows previews no records, got {status} with {answered}"
        );
        assert_eq!(
            records_of(&answered),
            Vec::<Value>::new(),
            "case {case}: expected no records, got {answered}"
        );
        assert!(
            answered.get("NextToken").is_none(),
            "case {case}: there is no further segment, got {answered}"
        );
    }

    // Data that IS there and could not be taken is reported as the failure it is, never as a
    // table of no rows: an object layout this reading does not take, and a location the object
    // store does not serve at all.
    for (case, descriptor, staged) in [
        (
            "a location whose objects are not lines of text",
            text_descriptor(
                "unreadable",
                json!({ "field.delim": "," }),
                json!({
                    "InputFormat":
                        "org.apache.hadoop.hive.ql.io.parquet.MapredParquetInputFormat",
                }),
            ),
            true,
        ),
        (
            "a location whose bucket the object store does not serve",
            text_descriptor("absent", json!({ "field.delim": "," }), json!({})),
            false,
        ),
    ] {
        let (router, _engine) = emulator_with_s3();
        if staged {
            stage_objects(
                &router,
                &bucket_of("unreadable"),
                &[("rows.parquet", "not lines of text")],
            )
            .await;
        }
        store_table(&router, "unreadable", "unreadable", COLUMNS, descriptor).await;
        let (status, refused) =
            read_records(&router, &qualified("unreadable"), 10, json!({})).await;
        assert_eq!(
            status, 400,
            "case {case}: a table whose data could not be read reports that, got {status} with \
             {refused}"
        );
        assert!(
            error_code(&refused).ends_with("FederationSourceException"),
            "case {case}: expected FederationSourceException, got {} in {refused}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            DATA_NOT_READ,
            "case {case}: expected the sentence for data that could not be read, got {refused}"
        );
        assert_eq!(
            refused
                .get("FederationSourceErrorCode")
                .and_then(Value::as_str),
            Some("InvalidResponseException"),
            "case {case}: the failure states that the source's answer was not one the connector \
             could read, got {refused}"
        );
    }
}

/// The boundary between the two sources: a read that NAMES a connection is served from that
/// connection's source and not from the catalog, so neither the qualified name of a table the
/// catalog holds nor its bare name is read against the catalog at all.
#[tokio::test]
async fn a_read_that_names_a_connection_is_not_served_from_the_catalog() {
    let (router, _engine) = emulator_with_s3();
    given_entity(&router, "both", &[("rows.csv", "a-1,1,1.0,true,Rome\n")]).await;
    // A connection whose source is outside this emulator: what such a read earns is that
    // source's federation failure, which is a refusal only the connection path reaches.
    ok(
        &router,
        "CreateConnection",
        &json!({
            "ConnectionInput": {
                "Name": "outside",
                "ConnectionType": "SALESFORCE",
                "ConnectionProperties": {},
            },
        }),
    )
    .await;

    for (case, entity) in [
        (
            "the qualified name of a table the catalog holds",
            qualified("both"),
        ),
        ("the bare name of that table", "both".to_string()),
    ] {
        let (status, refused) =
            read_records(&router, &entity, 5, json!({ "ConnectionName": "outside" })).await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("FederationSourceException"),
            "case {case}: expected the connection source's own failure, got {} in {refused}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            "Unable to connect to the SALESFORCE data source.",
            "case {case}: expected the connection source's failure, got {refused}"
        );
        assert_ne!(
            error_message(&refused),
            INVALID_ENTITY_NAME,
            "case {case}: the connection path judges no qualified name, got {refused}"
        );
    }
}
