// SPDX-License-Identifier: CC0-1.0

//! What `GetSchemaCreationStatus` DETAILS for an API that has no schema creation ongoing:
//! the fixed sentence followed by the id of the API the request addressed.
//!
//! The rule asserted here is stated over the whole class of such APIs rather than over the
//! one request that exposed the defect: wherever the call reports that no schema creation
//! is ongoing, the `details` member is that one fixed text with the request's `apiId`
//! interpolated — so the sentence identifies WHICH API has no schema-creation activity, and
//! two APIs read at the same instant are detailed differently because they are different
//! APIs.
//!
//! The fixed text is written out here rather than read off the service: it is what recorded
//! behaviour supplies for this state (the model documents what the member carries, not its
//! wording), so the suite pins the wording and the interpolation independently of the
//! helper the handler happens to build it with.
//!
//! The rows differ along what the rule generalises over: the `apiType` of the API read, the
//! name it was created under (and so its length and alphabet), how many APIs are standing
//! beside it, and how many times the status is read. The id itself is the service's to
//! mint, so it is never written down here — each row asserts the detail against the id its
//! own `CreateGraphqlApi` answered with.
//!
//! The harness is the schema suites' own — the router the production emulator mounts,
//! `create_api`, `start_creation`/`creation_status` and the poll that waits for the creation
//! the clock owes — so every assertion goes through the routing, the (de)serialization and
//! the handlers the emulator serves.

use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;

use crate::schema_creation::{await_settled_creation, creation_status, start_creation};
use crate::source_api_association::{create_api, router};

/// The FIXED text of the detail, as recorded behaviour supplies it; the id of the API the
/// request addressed follows it, and is the sentence's only variable part.
const NO_ONGOING_CREATION: &str = "No schema creation is ongoing in GraphQL API ";

/// One row of the table.
#[derive(Debug, Clone)]
struct Row {
    label: &'static str,
    /// The `apiType` the API is created with: a schema creation is a property of the API,
    /// whichever kind of API holds one.
    api_type: &'static str,
    /// The name the API is created under — nothing of it belongs in the detail. Every row's
    /// name carries a character an API id cannot (an id is lower-case letters and the
    /// digits 2..7, the alphabet `state::is_api_id` admits), so it cannot be a substring of
    /// the id by accident.
    name: &'static str,
    /// How many times the status is read; every read owes the same sentence.
    reads: usize,
}

/// The cases the rule is asserted over: both kinds of API that hold a schema, names of
/// very different length and alphabet, and a different number of reads each.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "a GraphQL API read once",
            api_type: state::GRAPHQL_API_TYPE,
            name: "A1",
            reads: 1,
        },
        Row {
            label: "a GraphQL API with a long name, read repeatedly",
            api_type: state::GRAPHQL_API_TYPE,
            name: "no-ongoing-creation-detail-over-a-considerably-longer-api-name_0123456789",
            reads: 4,
        },
        Row {
            label: "a Merged API read twice",
            api_type: state::MERGED_API_TYPE,
            name: "No_Ongoing_Creation_MERGED",
            reads: 2,
        },
    ]
}

#[tokio::test]
async fn the_detail_of_an_api_with_no_creation_ongoing_is_the_fixed_text_and_its_own_api_id() {
    let router = router();
    // What each API was detailed as, so the rows are held to being detailed differently.
    let mut reported: Vec<(String, String)> = Vec::new();

    for row in rows() {
        let api = create_api(&router, row.name, row.api_type).await;
        let expected = format!("{NO_ONGOING_CREATION}{}", api.id);

        for read in 1..=row.reads {
            let answer = creation_status(&router, &api.id).await;
            assert_eq!(
                answer.status, 200,
                "case {:?} read {read}: expected GetSchemaCreationStatus 200, got {} {:?}",
                row.label, answer.status, answer.body
            );
            assert_eq!(
                answer.body["status"].as_str(),
                Some(state::SCHEMA_NOT_APPLICABLE),
                "case {:?} read {read}: expected the state no creation applies to, got {:?}",
                row.label,
                answer.body
            );
            let detail = answer.body["details"].as_str().unwrap_or_default();
            assert_eq!(
                detail, expected,
                "case {:?} read {read}: expected the detail {expected:?}, got {:?}",
                row.label, answer.body
            );
            assert!(
                !detail.contains(row.name),
                "case {:?} read {read}: expected a detail that names the API by id and not by \
                 name, got {detail:?}",
                row.label
            );
        }

        reported.push((api.id, expected));
    }

    // The sentence is the API's own: no row's detail is another row's, and no row's detail
    // names another row's API.
    for (id, detail) in &reported {
        for (other_id, other_detail) in &reported {
            if other_id == id {
                continue;
            }
            assert_ne!(
                detail, other_detail,
                "case two APIs with no creation ongoing: expected {id:?} and {other_id:?} to be \
                 detailed differently, got {detail:?}"
            );
            assert!(
                !detail.contains(other_id.as_str()),
                "case the API {id:?}: expected a detail naming only itself, got {detail:?}"
            );
        }
    }

    // The fixed part of the sentence is exactly what the service publishes, so a creation
    // that is ongoing or has run is told apart from this state by that prefix alone.
    assert_eq!(
        state::SCHEMA_NOT_APPLICABLE_DETAIL_PREFIX, NO_ONGOING_CREATION,
        "case the fixed text: expected the published prefix to be {NO_ONGOING_CREATION:?}, got \
         {:?}",
        state::SCHEMA_NOT_APPLICABLE_DETAIL_PREFIX
    );
}

#[tokio::test]
async fn a_creation_in_flight_or_performed_is_not_detailed_as_none_being_ongoing() {
    let router = router();
    let api = create_api(
        &router,
        "no-ongoing-creation-then-one-runs",
        state::GRAPHQL_API_TYPE,
    )
    .await;

    // Before anything is submitted the API has no creation ongoing, and is detailed so.
    let fresh = creation_status(&router, &api.id).await;
    assert_eq!(
        fresh.body["details"].as_str(),
        Some(format!("{NO_ONGOING_CREATION}{}", api.id).as_str()),
        "case the fresh API: expected the detail of no creation being ongoing, got {:?}",
        fresh.body
    );

    let started = start_creation(
        &router,
        &api.id,
        b"schema { query: Query }\ntype Query {\n  hello: String\n}\n",
    )
    .await;
    assert_eq!(
        started.status, 200,
        "case the creation that is submitted: expected StartSchemaCreation 200, got {} {:?}",
        started.status, started.body
    );

    // A creation IS ongoing now, and one has run afterwards: neither state may be detailed
    // as none being ongoing, whichever API id would be interpolated into that sentence.
    for (case, answer) in [
        ("the creation in flight", creation_status(&router, &api.id).await),
        (
            "the creation that has run",
            await_settled_creation(&router, &api.id, "the creation that has run").await,
        ),
    ] {
        let detail = answer.body["details"].as_str().unwrap_or_default();
        assert!(
            !detail.starts_with(NO_ONGOING_CREATION),
            "case {case:?}: expected the creation's own detail, got {detail:?}"
        );
        assert!(
            !detail.is_empty(),
            "case {case:?}: expected the status to come with a detail, got {:?}",
            answer.body
        );
    }
}
