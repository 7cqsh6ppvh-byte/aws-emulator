// SPDX-License-Identifier: CC0-1.0

//! WHEN `lastSuccessfulMergeDate` appears on one association, end to end over HTTP.
//!
//! RULE: `SourceApiAssociation$lastSuccessfulMergeDate` is "the datetime value of the last
//! successful merge of the source API association" and is an OPTIONAL member
//! (`smithy_query(query="shape", shape="SourceApiAssociation")`), so it is written by a
//! merge that was PERFORMED and by nothing else: it stays absent while every merge of the
//! association has failed — a merge of a source API that holds no type carries nothing and
//! is not performed — and appears, carrying that merge's instant, on the first merge that
//! did carry a schema.
//!
//! The suite asserts that ORDER on ONE association, which is what no single-state row can:
//! the same association is read before any merge has succeeded (no date) and after one has
//! (a date), so a service that stamped the member at association time, or on a merge that
//! failed, fails here. `source_api_merge_without_types` asserts the two outcomes
//! themselves; this suite asserts the transition between them.
//!
//! The rows differ along what the rule generalises over: which operation created the
//! association (`AssociateMergedGraphqlApi` addresses the source API,
//! `AssociateSourceGraphqlApi` the Merged API) and the `MergeType` it merges under — under
//! `MANUAL_MERGE` the merge that finally succeeds is the one `StartSchemaMerge` asks for,
//! and the association still reports no date while none has been asked for, while an
//! `AUTO_MERGE` association needs no call at all once its source API's schema is created.
//!
//! Every wait is a poll on the CONDITION bounded by the association suite's generous
//! deadline (`await_terminal_merge`, `await_creation`), so a loaded machine and a fast one
//! reach the same assertions. The harness is the one the association and schema suites
//! already carry, so every assertion goes through the router the production emulator mounts.

use serde_json::{json, Value};
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::merge_requires_source_types::no_types_detail;
use crate::schema_creation::{await_creation, get_type, start_creation};
use crate::source_api_association::{
    associate_path, await_terminal_merge, call, create_pair, get_path, read_association, router,
    Api,
};

/// Which of the two operations that create ONE association the row calls.
#[derive(Debug, Clone, Copy)]
enum Through {
    /// `AssociateMergedGraphqlApi`: the path names the source API, the body the Merged API.
    TheSourceApi,
    /// `AssociateSourceGraphqlApi`: the path names the Merged API, the body the source API.
    TheMergedApi,
}

/// One row: which side created the association, the `MergeType` it merges under, and the
/// schema its source API is eventually given.
#[derive(Debug)]
struct Case {
    label: &'static str,
    through: Through,
    /// The `mergeType` the `sourceApiAssociationConfig` asks for. Source:
    /// `smithy_query(query="shape", shape="SourceApiAssociationConfig")` — "Valid merge
    /// types are `MANUAL_MERGE` (default) and `AUTO_MERGE`".
    merge_type: &'static str,
    /// The document the source API's schema is created from, once the failed merge has been
    /// observed.
    document: &'static str,
    /// The type names `document` declares, each of which the Merged API must hold once the
    /// merge that carried them has been performed.
    types: &'static [&'static str],
}

/// The table: both association paths and both merge types, with documents of different
/// sizes behind them.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "manual merge, associated from the source api",
            through: Through::TheSourceApi,
            merge_type: "MANUAL_MERGE",
            document: "type Query {\n  note: Note\n}\ntype Note {\n  id: ID!\n}\n",
            types: &["Note", "Query"],
        },
        Case {
            label: "auto merge, associated from the merged api",
            through: Through::TheMergedApi,
            merge_type: "AUTO_MERGE",
            document: "type Query {\n  mood: Mood\n}\nenum Mood {\n  GOOD\n  BAD\n}\n",
            types: &["Mood", "Query"],
        },
    ]
}

/// Create the row's association and answer the `associationId` the service minted.
async fn associate(router: &MultiServiceRouter, case: &Case, source: &Api, merged: &Api) -> String {
    let (path, mut body) = match case.through {
        Through::TheSourceApi => (
            associate_path(&source.id),
            json!({"mergedApiIdentifier": merged.id}),
        ),
        Through::TheMergedApi => (
            format!("/v1/mergedApis/{}/sourceApiAssociations", merged.id),
            json!({"sourceApiIdentifier": source.id}),
        ),
    };
    body["sourceApiAssociationConfig"] = json!({"mergeType": case.merge_type});
    let created = call(router, "POST", &path, Some(body)).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: expected the association to be created, got {} {:?}",
        case.label, created.status, created.body
    );
    created.body["sourceApiAssociation"]["associationId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn the_merge_date_appears_only_once_a_merge_has_been_performed() {
    let router = router();

    for case in cases() {
        let (source, merged) = create_pair(&router, case.label).await;
        // The association is created while its source API holds no type, so the merge it
        // schedules has nothing to carry.
        let association_id = associate(&router, &case, &source, &merged).await;

        let failed = await_terminal_merge(&router, case.label, &merged.id, &association_id).await;
        assert_eq!(
            failed["sourceApiAssociationStatus"].as_str(),
            Some(state::MERGE_FAILED),
            "case {:?}: expected the merge of a source API with no type not to have been \
             performed, got {failed:?}",
            case.label
        );
        assert_eq!(
            failed["sourceApiAssociationStatusDetail"].as_str(),
            Some(no_types_detail(&source.id).as_str()),
            "case {:?}: expected the detail to state which API no type was found in, got {:?}",
            case.label,
            failed["sourceApiAssociationStatusDetail"]
        );
        assert!(
            failed["lastSuccessfulMergeDate"].is_null(),
            "case {:?}: expected no merge date before any merge has succeeded, got {:?}",
            case.label,
            failed["lastSuccessfulMergeDate"]
        );

        // Now the source API gets a type system.
        let started = start_creation(&router, &source.id, case.document.as_bytes()).await;
        assert_eq!(
            started.status, 200,
            "case {:?}: expected StartSchemaCreation 200, got {} {:?}",
            case.label, started.status, started.body
        );
        await_creation(&router, &source.id, case.label).await;

        // A `MANUAL_MERGE` association keeps what its last performed merge carried until a
        // merge is ASKED for, so the schema alone moves nothing: still no date. An
        // `AUTO_MERGE` association needs no call — the change in its source API is what
        // schedules the merge that carries it.
        if case.merge_type == "MANUAL_MERGE" {
            let unmerged =
                read_association(&router, case.label, &merged.id, &association_id).await;
            assert!(
                unmerged["lastSuccessfulMergeDate"].is_null(),
                "case {:?}: expected no merge date while no merge has been asked for, got {:?}",
                case.label,
                unmerged["lastSuccessfulMergeDate"]
            );
            let initiated = call(
                &router,
                "POST",
                &format!("{}/merge", get_path(&merged.id, &association_id)),
                None,
            )
            .await;
            assert_eq!(
                initiated.status, 200,
                "case {:?}: expected StartSchemaMerge 200, got {} {:?}",
                case.label, initiated.status, initiated.body
            );
        }

        // That merge HAD a schema to carry, so it was performed — and the member appears
        // with it.
        let merged_at = await_terminal_merge(&router, case.label, &merged.id, &association_id).await;
        assert_eq!(
            merged_at["sourceApiAssociationStatus"].as_str(),
            Some(state::MERGE_SUCCESS),
            "case {:?}: expected the merge of a source API that declares types to have been \
             performed, got {merged_at:?}",
            case.label
        );
        let expected_detail = format!(
            "Successfully merged source GraphQL API (API Id: {}, Association Id: \
             {association_id})",
            source.id
        );
        assert_eq!(
            merged_at["sourceApiAssociationStatusDetail"].as_str(),
            Some(expected_detail.as_str()),
            "case {:?}: expected the detail {expected_detail:?}, got {:?}",
            case.label,
            merged_at["sourceApiAssociationStatusDetail"]
        );
        let date: Value = merged_at["lastSuccessfulMergeDate"].clone();
        assert!(
            date.as_f64().is_some_and(|epoch| epoch > 0.0),
            "case {:?}: expected the merge date the performed merge left, got {date:?}",
            case.label
        );

        // The date is the merge's own instant, not the moment somebody looked: reading the
        // association again reports the same one.
        let reread = read_association(&router, case.label, &merged.id, &association_id).await;
        assert_eq!(
            reread["lastSuccessfulMergeDate"], date,
            "case {:?}: expected the merge date to stay where the merge left it, got {:?}",
            case.label,
            reread["lastSuccessfulMergeDate"]
        );

        // And the merge the date reports is one the Merged API's schema HOLDS: every type
        // the document declared is readable on the merged API id.
        for type_name in case.types {
            let held = get_type(&router, &merged.id, type_name, state::SDL_FORMAT).await;
            assert_eq!(
                held.status, 200,
                "case {:?}, type {type_name:?}: expected the merged API to hold the type the \
                 performed merge carried, got {} {:?}",
                case.label, held.status, held.body
            );
        }
    }
}
