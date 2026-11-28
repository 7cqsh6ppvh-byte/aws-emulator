// SPDX-License-Identifier: CC0-1.0

//! What a merge CARRIES, end to end over HTTP: the source API's type system, and what the
//! association reports when there is none to carry.
//!
//! Three rules are asserted here, each over a TABLE spanning what the rule generalises
//! over rather than over the one request that exposed the defect:
//!
//! 1. a merge carries the source API's type system into the Merged API, so a merge whose
//!    source API holds NO type when it comes due has nothing to carry and is not
//!    performed: the association reaches `MERGE_FAILED` with the service's no-types
//!    detail — naming the account that holds the source API and that API's own `apiId` —
//!    reports no `lastSuccessfulMergeDate`, and the Merged API holds no type from it.
//!    The rows span HOW the source API comes to hold nothing (no schema was ever created,
//!    and a schema creation that failed) and which of the two operations created the
//!    association;
//! 2. a merge whose source API DOES hold types is performed: `MERGE_SUCCESS`, the detail
//!    that names the merged source API and the association, a merge date, and those types
//!    on the Merged API — over rows spanning one type, several types of different kinds,
//!    and a source schema whose creation was still owed when the merge was scheduled;
//! 3. the `associationId` the service generates is a UUID and the association's ARN is
//!    built from it, and every projection of the association — the create, the read, the
//!    listing's summary and the update — reports that same identity; at association time
//!    the merge has only been SCHEDULED, so no status detail is reported for an attempt
//!    that has not happened.
//!
//! Nothing waits for a fixed time where a transition the clock owes is involved: the waits
//! are polls on the CONDITION bounded by the association suite's generous deadline, so a
//! loaded machine and a fast one reach the same assertions. The harness (`router`, `call`,
//! `create_pair`, `await_terminal_merge`) is the one the association suites already carry,
//! so every assertion goes through the router the production emulator mounts: routing,
//! restJson1 (de)serialization, the handlers and the shared engine together.

use serde_json::{json, Value};
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::schema_creation::{await_creation, await_settled_creation, get_type, start_creation};
use crate::source_api_association::{
    associate_path, await_terminal_merge, call, create_pair, get_path, is_canonical_uuid,
    read_association, router, Answer, Api, ACCOUNT, REGION,
};

/// `AssociateSourceGraphqlApi`'s path: the association collection of a Merged API.
fn merged_api_associations_path(merged_api_id: &str) -> String {
    format!("/v1/mergedApis/{merged_api_id}/sourceApiAssociations")
}

/// `ListSourceApiAssociations`' path: the associations of the API `api_id`, whichever
/// side of them it is.
fn associations_listing_path(api_id: &str) -> String {
    format!("/v1/apis/{api_id}/sourceApiAssociations")
}

/// Every member `SourceApiAssociationSummary` declares, sorted — "the ARNs and IDs of
/// associations, Merged APIs, and source APIs", plus the description. Sorted because a
/// JSON object's members are unordered, so the projection's content is what is asserted.
///
/// Source: `smithy_query(query="shape", shape="SourceApiAssociationSummary")`.
const SUMMARY_MEMBERS: &[&str] = &[
    "associationArn",
    "associationId",
    "description",
    "mergedApiArn",
    "mergedApiId",
    "sourceApiArn",
    "sourceApiId",
];

/// A schema document whose creation FAILS, so the API it was submitted on holds no type:
/// it refers to a type nothing defines.
///
/// Source for the failure: the `StartSchemaCreation` document rules the
/// `schema_creation` suite pins — a field whose type the document does not declare.
const UNRESOLVABLE_DOCUMENT: &[u8] = b"type Query {\n  post: Post\n}\n";

/// Which of the two operations that create ONE association a row calls.
///
/// AppSync creates one and the same link from either side, so every rule asserted here is
/// asserted through both.
#[derive(Debug, Clone, Copy)]
enum Through {
    /// `AssociateMergedGraphqlApi`: addresses the source API, names the Merged API in the
    /// body.
    MergedApiNamedInTheBody,
    /// `AssociateSourceGraphqlApi`: addresses the Merged API, names the source API in the
    /// body.
    SourceApiNamedInTheBody,
}

/// Both sides, so every row runs through each.
const BOTH_SIDES: &[Through] = &[
    Through::MergedApiNamedInTheBody,
    Through::SourceApiNamedInTheBody,
];

impl Through {
    /// The operation this side calls, for an assertion message.
    fn name(self) -> &'static str {
        match self {
            Self::MergedApiNamedInTheBody => "AssociateMergedGraphqlApi",
            Self::SourceApiNamedInTheBody => "AssociateSourceGraphqlApi",
        }
    }

    /// Create the association between `source` and `merged` from this side, with
    /// `description` on it.
    async fn associate(
        self,
        router: &MultiServiceRouter,
        source: &Api,
        merged: &Api,
        description: &str,
    ) -> Answer {
        let (path, mut body) = match self {
            Self::MergedApiNamedInTheBody => (
                associate_path(&source.id),
                json!({"mergedApiIdentifier": merged.id}),
            ),
            Self::SourceApiNamedInTheBody => (
                merged_api_associations_path(&merged.id),
                json!({"sourceApiIdentifier": source.id}),
            ),
        };
        body["description"] = json!(description);
        call(router, "POST", &path, Some(body)).await
    }
}

/// Create the association this row needs and answer the body the create reported, holding
/// it to having SCHEDULED a merge it has not attempted yet.
async fn associate_scheduled(
    router: &MultiServiceRouter,
    label: &str,
    through: Through,
    source: &Api,
    merged: &Api,
) -> Value {
    let created = through.associate(router, source, merged, label).await;
    assert_eq!(
        created.status,
        200,
        "case {label:?}: expected {} 200, got {} {:?}",
        through.name(),
        created.status,
        created.body
    );
    let association = created.body["sourceApiAssociation"].clone();
    assert_eq!(
        association["sourceApiAssociationStatus"].as_str(),
        Some(state::MERGE_SCHEDULED),
        "case {label:?}: expected the create to schedule the merge ({:?}), got {association:?}",
        state::MERGE_SCHEDULED
    );
    assert!(
        association["sourceApiAssociationStatusDetail"].is_null(),
        "case {label:?}: expected no status detail for a merge that has not been attempted, got \
         {:?}",
        association["sourceApiAssociationStatusDetail"]
    );
    association
}

/// The `associationId` the create reported.
fn association_id(association: &Value) -> String {
    association["associationId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// How a source API comes to hold no type at all by the time its merge comes due.
#[derive(Debug, Clone, Copy)]
enum NoTypes {
    /// No `StartSchemaCreation` was ever made on it, so it never had a type system.
    NoSchemaWasEverCreated,
    /// A schema creation was made and FAILED, so it installed nothing.
    ACreationThatFailed,
}

/// Both ways, so the rule is asserted on the class rather than on an API that was simply
/// left alone.
const EVERY_WAY_TO_HOLD_NOTHING: &[NoTypes] = &[
    NoTypes::NoSchemaWasEverCreated,
    NoTypes::ACreationThatFailed,
];

impl NoTypes {
    fn label(self) -> &'static str {
        match self {
            Self::NoSchemaWasEverCreated => "no schema was ever created",
            Self::ACreationThatFailed => "a schema creation that failed",
        }
    }

    /// Bring `api_id` into this state.
    async fn arrange(self, router: &MultiServiceRouter, label: &str, api_id: &str) {
        match self {
            Self::NoSchemaWasEverCreated => {}
            Self::ACreationThatFailed => {
                let started = start_creation(router, api_id, UNRESOLVABLE_DOCUMENT).await;
                assert_eq!(
                    started.status, 200,
                    "case {label:?}: expected StartSchemaCreation 200, got {} {:?}",
                    started.status, started.body
                );
                let settled = await_settled_creation(router, api_id, label).await;
                assert_eq!(
                    settled.body["status"].as_str(),
                    Some(state::SCHEMA_FAILED),
                    "case {label:?}: expected the creation to have failed, got {:?}",
                    settled.body
                );
            }
        }
    }
}

/// Read the type names the API `api_id` holds through `ListTypes`.
///
/// The Merged API's own type listing is what BACKS a merge: a merge reported as performed
/// that installed nothing would leave the listing empty.
async fn listed_type_names(router: &MultiServiceRouter, label: &str, api_id: &str) -> Vec<String> {
    let listed = call(
        router,
        "GET",
        &format!("/v1/apis/{api_id}/types?format={}", state::SDL_FORMAT),
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {label:?}: expected ListTypes 200 on {api_id}, got {} {:?}",
        listed.status, listed.body
    );
    let mut names: Vec<String> = listed.body["types"]
        .as_array()
        .map(|types| {
            types
                .iter()
                .map(|held| held["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[tokio::test]
async fn a_merge_finding_no_type_in_its_source_api_is_not_performed() {
    let router = router();

    for how in EVERY_WAY_TO_HOLD_NOTHING {
        for through in BOTH_SIDES {
            let label = format!("{} through {}", how.label(), through.name());
            let (source, merged) = create_pair(&router, &label).await;
            how.arrange(&router, &label, &source.id).await;

            let association =
                associate_scheduled(&router, &label, *through, &source, &merged).await;
            let association_id = association_id(&association);

            // The merge the create scheduled comes due by itself, and the outcome it
            // reaches is the one a source API with no schema to carry can reach.
            let settled = await_terminal_merge(&router, &label, &merged.id, &association_id).await;
            let expected_detail = format!(
                "There's no types found in this API (AccountID: {ACCOUNT}, ApiId: {})",
                source.id
            );
            assert_eq!(
                settled["sourceApiAssociationStatus"].as_str(),
                Some(state::MERGE_FAILED),
                "case {label:?}: expected the merge of a source API with no type to reach {:?}, \
                 got {settled:?}",
                state::MERGE_FAILED
            );
            assert_eq!(
                settled["sourceApiAssociationStatusDetail"].as_str(),
                Some(expected_detail.as_str()),
                "case {label:?}: expected the detail {expected_detail:?}, got {:?}",
                settled["sourceApiAssociationStatusDetail"]
            );
            assert!(
                settled["lastSuccessfulMergeDate"].is_null(),
                "case {label:?}: expected no merge date for a merge that was not performed, got \
                 {:?}",
                settled["lastSuccessfulMergeDate"]
            );

            // Every projection of the association reports that same outcome: an update
            // configures the association and reports the state the merge left behind.
            let updated = call(
                &router,
                "POST",
                &get_path(&merged.id, &association_id),
                Some(json!({"description": "read back through the update"})),
            )
            .await;
            assert_eq!(
                updated.status, 200,
                "case {label:?}: expected UpdateSourceApiAssociation 200, got {} {:?}",
                updated.status, updated.body
            );
            for member in [
                "sourceApiAssociationStatus",
                "sourceApiAssociationStatusDetail",
                "lastSuccessfulMergeDate",
            ] {
                assert_eq!(
                    updated.body["sourceApiAssociation"][member],
                    settled[member],
                    "case {label:?}: expected the update to report {member} {:?}, got {:?}",
                    settled[member],
                    updated.body["sourceApiAssociation"][member]
                );
            }

            // The outcome is BACKED: a merge that was not performed carried no schema, so
            // the Merged API holds no type from it.
            let held = listed_type_names(&router, &label, &merged.id).await;
            assert!(
                held.is_empty(),
                "case {label:?}: expected the Merged API to hold no type after a merge that was \
                 not performed, got {held:?}"
            );
        }
    }
}

/// One row of the merge-carries table: the document the source API's schema is created
/// from, the type names the Merged API must then hold, and whether the association waits
/// for that creation before it schedules the merge.
#[derive(Debug)]
struct Carried {
    label: &'static str,
    /// The schema document, in GraphQL schema language.
    document: &'static str,
    /// The type names the document declares, sorted — what the Merged API must hold once
    /// the merge has been performed.
    types: &'static [&'static str],
    /// Whether the row waits for the source API's schema creation before associating, so
    /// the rows span a merge scheduled with the types already installed and one scheduled
    /// while their creation was still owed.
    await_the_creation_first: bool,
}

/// The documents a merge carries.
///
/// Source for the kinds the documents declare: GraphQL's SDL type definitions, which
/// `StartSchemaCreationRequest$definition` ("in GraphQL schema language format") is
/// written in. The rows differ in how many types the document declares, in which kinds,
/// and in whether the types were already installed when the merge was scheduled.
fn carried() -> Vec<Carried> {
    vec![
        Carried {
            label: "one object type",
            document: "type Query {\n  hello: String\n}\n",
            types: &["Query"],
            await_the_creation_first: true,
        },
        Carried {
            label: "several types of different kinds",
            document: "type Query {\n  widget: Widget\n}\n\
                       type Widget {\n  widgetId: ID!\n  shade: Shade\n}\n\
                       enum Shade {\n  LIGHT\n  DARK\n}\n",
            types: &["Query", "Shade", "Widget"],
            await_the_creation_first: true,
        },
        Carried {
            label: "a schema creation still owed when the merge was scheduled",
            document: "type Query {\n  greeting: String\n}\n",
            types: &["Query"],
            await_the_creation_first: false,
        },
    ]
}

#[tokio::test]
async fn a_merge_carries_the_types_its_source_api_holds() {
    let router = router();

    for case in carried() {
        for through in BOTH_SIDES {
            let label = format!("{} through {}", case.label, through.name());
            let (source, merged) = create_pair(&router, &label).await;

            let started = start_creation(&router, &source.id, case.document.as_bytes()).await;
            assert_eq!(
                started.status, 200,
                "case {label:?}: expected StartSchemaCreation 200, got {} {:?}",
                started.status, started.body
            );
            if case.await_the_creation_first {
                await_creation(&router, &source.id, &label).await;
            }

            let association =
                associate_scheduled(&router, &label, *through, &source, &merged).await;
            let association_id = association_id(&association);

            let settled = await_terminal_merge(&router, &label, &merged.id, &association_id).await;
            let expected_detail = format!(
                "Successfully merged source GraphQL API (API Id: {}, Association Id: \
                 {association_id})",
                source.id
            );
            assert_eq!(
                settled["sourceApiAssociationStatus"].as_str(),
                Some(state::MERGE_SUCCESS),
                "case {label:?}: expected the merge to have been performed, got {settled:?}"
            );
            assert_eq!(
                settled["sourceApiAssociationStatusDetail"].as_str(),
                Some(expected_detail.as_str()),
                "case {label:?}: expected the detail {expected_detail:?}, got {:?}",
                settled["sourceApiAssociationStatusDetail"]
            );
            assert!(
                settled["lastSuccessfulMergeDate"]
                    .as_f64()
                    .is_some_and(|epoch| epoch > 0.0),
                "case {label:?}: expected a merge date once the merge was performed, got {:?}",
                settled["lastSuccessfulMergeDate"]
            );

            // Backed by the Merged API's own schema: the types the merge carried are the
            // types it now holds, and each is readable through `GetType`.
            let held = listed_type_names(&router, &label, &merged.id).await;
            assert_eq!(
                held,
                case.types
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect::<Vec<String>>(),
                "case {label:?}: expected the Merged API to hold the types the merge carried, got \
                 {held:?}"
            );
            for name in case.types {
                let read = get_type(&router, &merged.id, name, state::SDL_FORMAT).await;
                assert_eq!(
                    read.status, 200,
                    "case {label:?}: expected GetType 200 for the merged type {name:?}, got {} \
                     {:?}",
                    read.status, read.body
                );
            }
        }
    }
}

#[tokio::test]
async fn every_projection_reports_the_uuid_association_id_the_create_minted() {
    let router = router();
    let mut minted: Vec<String> = Vec::new();

    for through in BOTH_SIDES {
        let label = format!("identity through {}", through.name());
        let (source, merged) = create_pair(&router, &label).await;

        let association = associate_scheduled(&router, &label, *through, &source, &merged).await;
        let association_id = association_id(&association);

        // The service generates the id, in the UUID form an `associationId` takes, and
        // the ARN is built from that id under the Merged API.
        assert!(
            is_canonical_uuid(&association_id),
            "case {label:?}: expected a canonical UUID associationId, got {association_id:?}"
        );
        assert!(
            !minted.contains(&association_id),
            "case {label:?}: expected a fresh associationId, got the already-minted \
             {association_id:?} (minted so far: {minted:?})"
        );
        minted.push(association_id.clone());
        let expected_arn = format!(
            "arn:aws:appsync:{REGION}:{ACCOUNT}:apis/{}/sourceApiAssociations/{association_id}",
            merged.id
        );
        assert_eq!(
            association["associationArn"].as_str(),
            Some(expected_arn.as_str()),
            "case {label:?}: expected the associationArn {expected_arn:?}, got {:?}",
            association["associationArn"]
        );

        // The read reports the same identity the create minted.
        let read = read_association(&router, &label, &merged.id, &association_id).await;
        for member in ["associationId", "associationArn"] {
            assert_eq!(
                read[member], association[member],
                "case {label:?}: expected the read to report {member} {:?}, got {:?}",
                association[member], read[member]
            );
        }

        // So does the listing's summary, which carries exactly the members the model
        // declares for it.
        let listed = call(
            &router,
            "GET",
            &associations_listing_path(&merged.id),
            None,
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "case {label:?}: expected ListSourceApiAssociations 200, got {} {:?}",
            listed.status, listed.body
        );
        let summaries = listed.body["sourceApiAssociationSummaries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            summaries.len(),
            1,
            "case {label:?}: expected exactly the one association of this Merged API, got \
             {summaries:?}"
        );
        let summary = summaries[0].clone();
        // The member SET, compared sorted: a JSON object's members are unordered, so what
        // the summary projection pins is which members it carries.
        let mut members: Vec<String> = summary
            .as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default();
        members.sort();
        assert_eq!(
            members, SUMMARY_MEMBERS,
            "case {label:?}: expected the summary to carry exactly {SUMMARY_MEMBERS:?}, got \
             {summary:?}"
        );
        for member in SUMMARY_MEMBERS {
            assert_eq!(
                summary[member], association[member],
                "case {label:?}: expected the summary's {member} to be the one the association \
                 reports ({:?}), got {:?}",
                association[member], summary[member]
            );
        }

        // And so does the update, which answers the association it wrote.
        let updated = call(
            &router,
            "POST",
            &get_path(&merged.id, &association_id),
            Some(json!({"description": "configured after the create"})),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {label:?}: expected UpdateSourceApiAssociation 200, got {} {:?}",
            updated.status, updated.body
        );
        for member in ["associationId", "associationArn"] {
            assert_eq!(
                updated.body["sourceApiAssociation"][member],
                association[member],
                "case {label:?}: expected the update to report {member} {:?}, got {:?}",
                association[member],
                updated.body["sourceApiAssociation"][member]
            );
        }
    }
}
