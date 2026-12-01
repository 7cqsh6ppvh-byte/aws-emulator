// SPDX-License-Identifier: CC0-1.0

//! `DeleteNotebook`, driven end to end over the same router the emulator boots (awsJson1_1,
//! `x-amz-target: AmazonAthena.DeleteNotebook`), and read back through every reader that
//! resolves a `NotebookId`.
//!
//! THE RULE UNDER TEST: a delete removes the ONE notebook its `NotebookId` addresses, so
//! every read of that id stops reporting it, its workgroup's listing stops listing it and
//! the name it held is free again — while every other notebook this account holds, the one
//! of the same name in another workgroup included, is left exactly as it was; a
//! `NotebookId` no create or import minted (a notebook already deleted among them) addresses
//! nothing to delete and is refused with the one miss refusal every notebook-addressed
//! operation of this service states, removing nothing.
//!
//! Each rule is asserted over a TABLE rather than one request: the rows differ along how the
//! notebook was minted (a create or an import), the size of the document it holds, the form
//! and the length of its name, how many notebooks the workgroup holds beside it and, for the
//! refusals, the shape of an id that names no notebook.
//!
//! Nothing here waits on the wall clock: a notebook has no transition owed, so every
//! assertion reads the state back over the wire straight after the call that wrote it.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, ERROR_CODE_INVALID_INPUT, ERROR_CODE_NOTEBOOK_NOT_FOUND, NOTEBOOK_TYPE_IPYNB,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, router};

/// The Spark enabled workgroup the notebooks under test live in.
const WORK_GROUP: &str = "spark-notebook-delete";

/// A SECOND Spark enabled workgroup, so a notebook of the same name in another workgroup is
/// seen to survive a delete: the name is unique within one workgroup only.
const OTHER_WORK_GROUP: &str = "spark-notebook-delete-other";

/// The PySpark engine version a Spark enabled workgroup selects, which is what makes the
/// workgroup one a notebook can live in.
const PYSPARK_ENGINE_VERSION: &str = "PySpark engine version 3";

/// Create a Spark enabled workgroup called `name`: a PySpark engine version and the
/// execution role a Spark session runs under.
async fn given_spark_work_group(router: &MultiServiceRouter, name: &str) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": name,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": PYSPARK_ENGINE_VERSION },
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkExecution"
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup {name} must be created, got {status} with {created:?}"
    );
}

/// Create an empty notebook called `name` in `work_group` and hand back the `NotebookId` it
/// minted.
async fn given_created_notebook(
    router: &MultiServiceRouter,
    work_group: &str,
    name: &str,
) -> String {
    let (status, created) = call(
        router,
        "CreateNotebook",
        &json!({ "WorkGroup": work_group, "Name": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the notebook {name} must be created, got {status} with {created:?}"
    );
    created["NotebookId"]
        .as_str()
        .unwrap_or_else(|| panic!("a create must answer with a NotebookId, got {created:?}"))
        .to_string()
}

/// Import a notebook called `name` holding `payload` into `work_group` and hand back the
/// `NotebookId` it minted.
async fn given_imported_notebook(
    router: &MultiServiceRouter,
    work_group: &str,
    name: &str,
    payload: &str,
) -> String {
    let (status, imported) = call(
        router,
        "ImportNotebook",
        &json!({
            "WorkGroup": work_group,
            "Name": name,
            "Type": NOTEBOOK_TYPE_IPYNB,
            "Payload": payload,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the notebook {name} must be imported, got {status} with {imported:?}"
    );
    imported["NotebookId"]
        .as_str()
        .unwrap_or_else(|| panic!("an import must answer with a NotebookId, got {imported:?}"))
        .to_string()
}

/// One `DeleteNotebook` call, as a client sends it.
async fn delete(router: &MultiServiceRouter, notebook_id: &str) -> (u16, Value) {
    call(
        router,
        "DeleteNotebook",
        &json!({ "NotebookId": notebook_id }),
    )
    .await
}

/// Whether every reader that resolves a `NotebookId` still reports the notebook `id`.
///
/// Asserted through the readers rather than against the store, so what is observed is what a
/// client observes: the metadata read, the export of the content and the notebook's session
/// listing. A notebook is reported by all three or by none of them — a state in between is
/// what this helper's own assertion fails on.
async fn is_reported(router: &MultiServiceRouter, id: &str) -> bool {
    let mut reported: Vec<(&str, bool)> = Vec::new();
    for operation in ["GetNotebookMetadata", "ExportNotebook", "ListNotebookSessions"] {
        let (status, body) = call(router, operation, &json!({ "NotebookId": id })).await;
        assert!(
            status == 200 || status == 400,
            "case {operation:?}: a read of {id} answers 200 or the miss refusal, got {status} \
             with {body:?}"
        );
        reported.push((operation, status == 200));
    }
    let answering = reported.iter().filter(|(_, found)| *found).count();
    assert!(
        answering == 0 || answering == reported.len(),
        "case {id:?}: every reader of a notebook must agree on whether it is held, got \
         {reported:?}"
    );
    answering == reported.len()
}

/// Assert that every reader of `id` refuses it with the one notebook-miss refusal, naming
/// the id asked for.
async fn assert_not_reported(router: &MultiServiceRouter, case: &str, id: &str) {
    for operation in ["GetNotebookMetadata", "ExportNotebook", "ListNotebookSessions"] {
        let (status, refused) = call(router, operation, &json!({ "NotebookId": id })).await;
        assert_refusal(
            &format!("{case}: {operation} after the delete"),
            status,
            &refused,
            ERROR_CODE_NOTEBOOK_NOT_FOUND,
            &state::notebook_not_found(id),
        );
    }
}

/// The names of the notebooks `work_group` holds, as its own listing reports them, sorted.
async fn listed_names(router: &MultiServiceRouter, work_group: &str) -> Vec<String> {
    let (status, listed) = call(
        router,
        "ListNotebookMetadata",
        &json!({ "WorkGroup": work_group, "MaxResults": 50 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the notebooks of {work_group} must be listable, got {status} with {listed:?}"
    );
    let mut names: Vec<String> = listed["NotebookMetadataList"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|entry| entry["Name"].as_str().map(str::to_string))
        .collect();
    names.sort();
    names
}

/// RULE: a delete removes the one notebook it addresses — every reader stops reporting it
/// and its workgroup stops listing it — and leaves every other notebook this account holds
/// alone.
#[tokio::test]
async fn a_delete_removes_the_one_notebook_it_addresses() {
    let router = router();
    given_spark_work_group(&router, WORK_GROUP).await;
    given_spark_work_group(&router, OTHER_WORK_GROUP).await;

    // The longest name the modelled `NotebookName` (len 1..255) admits.
    let longest_name = "n".repeat(255);
    // The rows differ along how the notebook was minted, the size of the document it holds
    // and the form and length of its name: a create (the empty ipynb document), an import of
    // a small document, an import of a hundred thousand bytes, a name outside ASCII and the
    // longest name the model admits.
    let rows: Vec<(&str, String)> = vec![
        ("a created notebook", "created".to_string()),
        ("an imported notebook", "imported".to_string()),
        ("an imported notebook of a hundred thousand bytes", "large".to_string()),
        ("a notebook named outside ASCII", "分析ノート".to_string()),
        ("a notebook of the longest name the model admits", longest_name.clone()),
    ];

    let mut held: Vec<(&str, String, String)> = Vec::new();
    for (case, name) in &rows {
        let id = match *case {
            "a created notebook" => given_created_notebook(&router, WORK_GROUP, name).await,
            "an imported notebook of a hundred thousand bytes" => {
                let payload = format!("{{\"cells\": [\"{}\"]}}", "a".repeat(100_000));
                given_imported_notebook(&router, WORK_GROUP, name, &payload).await
            }
            _ => given_imported_notebook(&router, WORK_GROUP, name, "{\"cells\": []}").await,
        };
        held.push((case, name.clone(), id));
    }

    // The same names in ANOTHER workgroup: a delete addresses one notebook, so none of these
    // may go with it.
    let mut elsewhere: Vec<(String, String)> = Vec::new();
    for (_, name, _) in &held {
        let id = given_imported_notebook(&router, OTHER_WORK_GROUP, name, "{}").await;
        elsewhere.push((name.clone(), id));
    }

    let mut remaining: Vec<String> = held.iter().map(|(_, name, _)| name.clone()).collect();
    remaining.sort();
    assert_eq!(
        listed_names(&router, WORK_GROUP).await,
        remaining,
        "case \"before any delete\": the workgroup lists every notebook minted in it"
    );

    for (case, name, id) in &held {
        assert!(
            is_reported(&router, id).await,
            "case {case:?}: the notebook must be reported before the delete"
        );

        let (status, answered) = delete(&router, id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteNotebook to answer 200, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            answered,
            json!({}),
            "case {case:?}: DeleteNotebookOutput models no members, got {answered:?}"
        );

        // Every reader of that id now refuses it, naming the id asked for.
        assert_not_reported(&router, case, id).await;

        // The workgroup stops listing exactly that notebook, and lists every other one.
        remaining.retain(|listed| listed != name);
        assert_eq!(
            listed_names(&router, WORK_GROUP).await,
            remaining,
            "case {case:?}: the delete must remove only {name:?} from the workgroup's listing"
        );

        // A repeat of the same delete addresses nothing: the notebook is already gone.
        let (status, refused) = delete(&router, id).await;
        assert_refusal(
            &format!("{case}: the same delete again"),
            status,
            &refused,
            ERROR_CODE_NOTEBOOK_NOT_FOUND,
            &state::notebook_not_found(id),
        );

        // And the notebook of the same name in the other workgroup is untouched.
        for (other_name, other_id) in &elsewhere {
            assert!(
                is_reported(&router, other_id).await,
                "case {case:?}: the notebook {other_name:?} of {OTHER_WORK_GROUP} must \
                 survive a delete in {WORK_GROUP}"
            );
        }
    }

    assert!(
        listed_names(&router, WORK_GROUP).await.is_empty(),
        "case \"after every delete\": the workgroup holds no notebook"
    );
    let mut expected_elsewhere: Vec<String> =
        elsewhere.iter().map(|(name, _)| name.clone()).collect();
    expected_elsewhere.sort();
    assert_eq!(
        listed_names(&router, OTHER_WORK_GROUP).await,
        expected_elsewhere,
        "case \"after every delete\": the other workgroup still holds every notebook of its \
         own"
    );
}

/// RULE: a `NotebookId` this account minted no notebook under addresses nothing to delete,
/// whatever the shape of the id, and a refused delete removes nothing.
#[tokio::test]
async fn a_delete_needs_a_notebook_this_account_holds() {
    let router = router();
    given_spark_work_group(&router, WORK_GROUP).await;
    let held = given_created_notebook(&router, WORK_GROUP, "analysis").await;
    let deleted = given_created_notebook(&router, WORK_GROUP, "gone").await;
    let (status, answered) = delete(&router, &deleted).await;
    assert_eq!(
        status, 200,
        "the notebook the next rows read as deleted must be deleted, got {status} with \
         {answered:?}"
    );

    // The rows differ along the SHAPE of an id of the modelled form
    // (`^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$`) that names no
    // notebook: a freshly minted one, every nibble zero, every nibble f, one differing from
    // a held id in its first character, and the id of a notebook already deleted.
    let flipped = format!(
        "{}{}",
        if held.starts_with('a') { "b" } else { "a" },
        &held[1..]
    );
    let misses = [
        ("an id no notebook was minted under", state::new_notebook_id()),
        (
            "every nibble zero",
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        (
            "every nibble f",
            "ffffffff-ffff-4fff-8fff-ffffffffffff".to_string(),
        ),
        ("one character from a held id", flipped),
        ("the id of a notebook already deleted", deleted.clone()),
    ];

    for (case, missing) in &misses {
        let (status, refused) = delete(&router, missing).await;
        assert_refusal(
            case,
            status,
            &refused,
            ERROR_CODE_NOTEBOOK_NOT_FOUND,
            &state::notebook_not_found(missing),
        );
    }

    // No refusal removed anything: the notebook this account does hold is still reported.
    assert!(
        is_reported(&router, &held).await,
        "a refused delete must remove nothing, and the held notebook is still reported"
    );
    assert_eq!(
        listed_names(&router, WORK_GROUP).await,
        vec!["analysis".to_string()],
        "a refused delete must leave the workgroup's listing as it was"
    );
}

/// RULE (the delete really frees what the notebook held): the name it carried can be used
/// again in its workgroup — under a NEW id — and a workgroup whose notebooks were all
/// deleted holds no contents a delete of the workgroup is refused over.
#[tokio::test]
async fn a_deleted_notebook_frees_its_name_and_its_workgroups_contents() {
    let router = router();
    given_spark_work_group(&router, WORK_GROUP).await;

    // The rows differ along how the notebook that frees the name was minted, and how the
    // notebook that takes the name back is: a create freed for a create, and an import freed
    // for an import carrying content of its own.
    let rows: Vec<(&str, bool, &str)> = vec![
        ("a name freed by deleting a created notebook", true, "{\"cells\": []}"),
        ("a name freed by deleting an imported notebook", false, "{\"cells\": [1]}"),
    ];

    for (case, created, payload) in rows {
        let name = format!("reused {case}");
        let first = if created {
            given_created_notebook(&router, WORK_GROUP, &name).await
        } else {
            given_imported_notebook(&router, WORK_GROUP, &name, payload).await
        };

        // The name is held, so a second notebook cannot take it.
        let (status, refused) = call(
            &router,
            "CreateNotebook",
            &json!({ "WorkGroup": WORK_GROUP, "Name": name }),
        )
        .await;
        assert_refusal(
            &format!("{case}: the name while it is held"),
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            &state::notebook_name_exists(WORK_GROUP, &name),
        );

        let (status, answered) = delete(&router, &first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the delete must answer 200, got {status} with {answered:?}"
        );

        // With the notebook gone the name is free, and what takes it is another notebook:
        // the id its create minted is not the id the delete removed.
        let second = if created {
            given_created_notebook(&router, WORK_GROUP, &name).await
        } else {
            given_imported_notebook(&router, WORK_GROUP, &name, payload).await
        };
        assert_ne!(
            second, first,
            "case {case:?}: the notebook minted after the delete must be another notebook"
        );
        assert!(
            is_reported(&router, &second).await,
            "case {case:?}: the notebook that took the name back must be reported"
        );
        assert_not_reported(&router, case, &first).await;

        let (status, answered) = delete(&router, &second).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the notebook that took the name back must be deletable, got \
             {status} with {answered:?}"
        );
    }

    // A workgroup still holding a notebook is not deleted by a request that did not ask for
    // its contents; once the notebook is deleted, the same request is served.
    let last = given_created_notebook(&router, WORK_GROUP, "the last one").await;
    let (status, refused) = call(
        &router,
        "DeleteWorkGroup",
        &json!({ "WorkGroup": WORK_GROUP }),
    )
    .await;
    assert_refusal(
        "a workgroup still holding a notebook",
        status,
        &refused,
        ERROR_CODE_INVALID_INPUT,
        &state::work_group_not_empty(WORK_GROUP),
    );

    let (status, answered) = delete(&router, &last).await;
    assert_eq!(
        status, 200,
        "the last notebook must be deletable, got {status} with {answered:?}"
    );
    let (status, answered) = call(
        &router,
        "DeleteWorkGroup",
        &json!({ "WorkGroup": WORK_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a workgroup whose notebooks were all deleted holds no contents, so the same delete \
         must be served, got {status} with {answered:?}"
    );
}
