// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what this service answers when a REVISION a request names is
//! not one the addressed web function carries: the modelled
//! `ResourceNotFoundException`, with ONE sentence that names the revision by the value
//! the request named it with and the function by the name the STORE holds it under.
//!
//! Every assertion goes over the wire through the same [`Emulator`] harness the
//! `web_function_lifecycle` suite uses: a request is built, dispatched through the
//! production router, and only the HTTP status, the `x-amzn-errortype` header and the
//! JSON body are inspected.
//!
//! The tests are tables: the rows differ along which operation reported the absent
//! revision (the revision read, and the endpoint weight rule on the endpoint create and
//! the endpoint update), which form the request addressed the FUNCTION in (its name or
//! its ARN), which form it named the REVISION in (an identifier or a revision ARN), and
//! which stored function it was looked for under. A read of a bare identifier under a
//! bare function name is only one row.
//!
//! The suite also pins the asymmetry this crate keeps on purpose: the sentence for an
//! absent FUNCTION echoes the identifier the request addressed it by, because there is
//! no resolved record to name.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::absent_function_message::absent_function_message;
use super::web_function_lifecycle::{
    build_config, expected_arn, percent_encoded, role_arn, Emulator, Reply,
};

/// The region every request is signed for: the Region a function, and therefore its
/// ARN, is created in.
const REGION: &str = "us-east-1";

/// The endpoint every update row patches.
const ENDPOINT_NAME: &str = "ep";

/// A `revisionId` in the shape this service mints them in (`^[0-9a-f-]{36}$`) that no
/// create ever minted, so a request naming it names nothing.
const ABSENT_REVISION_ID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// A second absent identifier that is NOT in the minted shape: `RevisionId` is
/// `@length(1..256)` with no pattern (source: `smithy_query(query="shape",
/// shape="RevisionId")`), so any label of that length is a legal value the handler has
/// to resolve and report on.
const ABSENT_REVISION_LABEL: &str = "not-a-minted-identifier";

/// The sentence every branch reports an absent revision with: the fixed text
/// `The revision ` … ` of web function ` … ` doesn't exist.` around its two variable
/// parts — the value the request named the revision with, verbatim, and the name the
/// store holds the function under. Written out here rather than taken from the
/// service's helper, so the test pins the wording.
fn absent_revision_message(revision_identifier: &str, stored_function_name: &str) -> String {
    format!(
        "The revision {revision_identifier} of web function {stored_function_name} doesn't exist."
    )
}

/// The ARN form of a revision of `function_name`:
/// `<functionArn>/revision/<revisionId>` (see `OPERATIONS.md` / the revision ARN the
/// create reports). `revisionId` "can specify either of the following: The revision
/// identifier. The revision ARN." (source: `smithy_query(query="doc",
/// shape="GetWebFunctionRevisionRequest", member="revisionId")`), so this is the other
/// form a request may name the same revision in.
fn revision_arn(function_name: &str, revision_id: &str) -> String {
    format!(
        "{}/revision/{revision_id}",
        expected_arn(REGION, function_name)
    )
}

/// A `revisionConfig` good enough for the one revision each function below carries.
fn initial_revision(case: &str) -> Value {
    json!({
        "buildConfig": build_config("nodejs24.x", "demo-bucket", "app.zip", None),
        "serviceConfig": { "executionRoleArn": role_arn(case) },
    })
}

/// `PUT /web-functions` with a function whose only revision is the minimal one, plus
/// `PUT /web-functions/{functionName}/endpoints` with the one endpoint the update rows
/// patch. Reports the `revisionId` the create minted — the revision that IS stored, so
/// a row can tell "absent" from "never looked up".
async fn function_with_a_revision_and_an_endpoint(
    emulator: &Emulator,
    function_name: &str,
) -> String {
    let created = emulator
        .send(
            "PUT",
            "/web-functions",
            REGION,
            Some(json!({
                "functionName": function_name,
                "revisionConfig": initial_revision(function_name),
            })),
        )
        .await;
    assert_eq!(
        created.status, 202,
        "setup {function_name}: CreateWebFunction expected 202, got {} with {:?}",
        created.status, created.body
    );
    let revision_id = created
        .field("revision")
        .and_then(|revision| revision.get("revisionId"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "setup {function_name}: the create reports its initial revision, got {:?}",
                created.body
            )
        })
        .to_string();

    let endpoint = emulator
        .send(
            "PUT",
            &format!("/web-functions/{function_name}/endpoints"),
            REGION,
            Some(json!({
                "endpointName": ENDPOINT_NAME,
                "endpointType": "HomeRegion",
                "authType": "IamAuth",
                "revisionWeights": [{ "revisionId": revision_id, "weight": 100 }],
            })),
        )
        .await;
    assert_eq!(
        endpoint.status, 202,
        "setup {function_name}: CreateWebFunctionEndpoint expected 202, got {} with {:?}",
        endpoint.status, endpoint.body
    );
    revision_id
}

/// Which operation reports the absent revision.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reporter {
    /// `GetWebFunctionRevision` — the revision is the resource the request addresses.
    Read,
    /// `CreateWebFunctionEndpoint` — the revision is named by a `revisionWeights`
    /// entry.
    EndpointCreate,
    /// `UpdateWebFunctionEndpoint` — same rule, one operation along.
    EndpointUpdate,
}

/// Send `reporter`'s request, addressing the function by `function_id` and naming the
/// revision by `revision_identifier`. `slot` keeps each endpoint create under an
/// `endpointName` of its own, so no row is refused for a name another row took.
async fn report_absent_revision(
    emulator: &Emulator,
    reporter: Reporter,
    function_id: &str,
    revision_identifier: &str,
    slot: usize,
) -> Reply {
    let label = percent_encoded(function_id);
    let weights = json!([{ "revisionId": revision_identifier, "weight": 100 }]);
    match reporter {
        Reporter::Read => {
            emulator
                .send(
                    "GET",
                    &format!(
                        "/web-functions/{label}/revisions/{}",
                        percent_encoded(revision_identifier)
                    ),
                    REGION,
                    None,
                )
                .await
        }
        Reporter::EndpointCreate => {
            emulator
                .send(
                    "PUT",
                    &format!("/web-functions/{label}/endpoints"),
                    REGION,
                    Some(json!({
                        "endpointName": format!("added-{slot}"),
                        "endpointType": "HomeRegion",
                        "authType": "IamAuth",
                        "revisionWeights": weights,
                    })),
                )
                .await
        }
        Reporter::EndpointUpdate => {
            emulator
                .send(
                    "PATCH",
                    &format!("/web-functions/{label}/endpoints/{ENDPOINT_NAME}"),
                    REGION,
                    Some(json!({ "revisionWeights": weights })),
                )
                .await
        }
    }
}

/// One row of the table: the request, and the sentence it has to be refused with.
struct Case {
    case: &'static str,
    reporter: Reporter,
    /// What the request addressed the function by: its name or its ARN.
    function_id: String,
    /// What the request named the revision by.
    revision_identifier: String,
    /// The name the store holds the addressed function under.
    stored_function_name: &'static str,
}

/// RULE: a refusal that reports a sub-resource of a web function as absent names the
/// sub-resource by the value the request named it with, verbatim, and names the
/// function by the name the store holds it under — so the one sentence does not change
/// with the form the request addressed the function in, nor with the operation that
/// applied the rule.
#[tokio::test]
async fn an_absent_revision_is_reported_by_the_stored_function_name() {
    let emulator = Emulator::new();
    // Two stored functions, so the sentence is pinned against the name of the function
    // the revision was looked for under rather than against one literal.
    let plain = "revision-reader";
    let underscored = "revision_reader_2";
    for name in [plain, underscored] {
        function_with_a_revision_and_an_endpoint(&emulator, name).await;
    }

    let mut rows: Vec<Case> = Vec::new();
    let mut slot = 0;
    for stored_function_name in [plain, underscored] {
        // The two forms `functionName` accepts: "The function name, for example
        // my-function. The function ARN." (source: `smithy_query(query="doc",
        // shape="GetWebFunctionRevisionRequest", member="functionName")`).
        for (addressing, function_id) in [
            ("by-name", stored_function_name.to_string()),
            ("by-arn", expected_arn(REGION, stored_function_name)),
        ] {
            // The forms a revision may be named in, plus a label outside the minted
            // shape: all three are values the store does not hold.
            for (naming, revision_identifier) in [
                ("id", ABSENT_REVISION_ID.to_string()),
                ("label", ABSENT_REVISION_LABEL.to_string()),
                (
                    "revision-arn",
                    revision_arn(stored_function_name, ABSENT_REVISION_ID),
                ),
            ] {
                for reporter in [
                    Reporter::Read,
                    Reporter::EndpointCreate,
                    Reporter::EndpointUpdate,
                ] {
                    rows.push(Case {
                        case: match (addressing, naming) {
                            ("by-name", "id") => "by-name/id",
                            ("by-name", "label") => "by-name/label",
                            ("by-name", _) => "by-name/revision-arn",
                            ("by-arn", "id") => "by-arn/id",
                            ("by-arn", "label") => "by-arn/label",
                            _ => "by-arn/revision-arn",
                        },
                        reporter,
                        function_id: function_id.clone(),
                        revision_identifier: revision_identifier.clone(),
                        stored_function_name,
                    });
                }
            }
        }
    }

    for row in rows {
        let case = format!(
            "{} {:?} under {}",
            row.case, row.reporter, row.stored_function_name
        );
        slot += 1;
        let refused = report_absent_revision(
            &emulator,
            row.reporter,
            &row.function_id,
            &row.revision_identifier,
            slot,
        )
        .await;
        assert_eq!(
            refused.status, 404,
            "case {case}: expected 404, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error(),
            "ResourceNotFoundException",
            "case {case}: expected ResourceNotFoundException, got {:?} with {:?}",
            refused.error(),
            refused.body
        );
        let expected =
            absent_revision_message(&row.revision_identifier, row.stored_function_name);
        assert_eq!(
            refused.string("message"),
            Some(expected.clone()),
            "case {case}: expected {expected:?}, got {:?}",
            refused.string("message")
        );
    }
}

/// RULE, stated as the invariant the one helper exists for: for a given stored function
/// and a given value naming an absent revision, every operation that applies the rule
/// reports the SAME sentence, in whichever form the request addressed the function — so
/// the set of sentences the paths produce has exactly one member.
#[tokio::test]
async fn the_absent_revision_sentence_does_not_drift_between_the_paths() {
    let emulator = Emulator::new();
    let function_name = "revision-sentence";
    function_with_a_revision_and_an_endpoint(&emulator, function_name).await;

    let mut slot = 0;
    for revision_identifier in [
        ABSENT_REVISION_ID.to_string(),
        ABSENT_REVISION_LABEL.to_string(),
    ] {
        let mut sentences: BTreeSet<String> = BTreeSet::new();
        for function_id in [
            function_name.to_string(),
            expected_arn(REGION, function_name),
        ] {
            for reporter in [
                Reporter::Read,
                Reporter::EndpointCreate,
                Reporter::EndpointUpdate,
            ] {
                slot += 1;
                let refused = report_absent_revision(
                    &emulator,
                    reporter,
                    &function_id,
                    &revision_identifier,
                    slot,
                )
                .await;
                sentences.insert(refused.string("message").unwrap_or_else(|| {
                    panic!(
                        "case {reporter:?} addressing {function_id}: the refusal carries a \
                         message, got {:?}",
                        refused.body
                    )
                }));
            }
        }
        let expected = absent_revision_message(&revision_identifier, function_name);
        assert_eq!(
            sentences,
            BTreeSet::from([expected.clone()]),
            "case {revision_identifier}: every path reports {expected:?}, got {sentences:?}"
        );
    }
}

/// RULE: the FUNCTION-absent sentence is the one that echoes the identifier the request
/// addressed the function by, verbatim — a function the store does not hold has no
/// stored name to report. The revision sentence resolving its function therefore does
/// not generalise to it, which is the asymmetry this row pins.
#[tokio::test]
async fn an_absent_function_is_still_reported_by_the_identifier_the_request_used() {
    let emulator = Emulator::new();
    let absent = "no-such-function";
    for function_id in [absent.to_string(), expected_arn(REGION, absent)] {
        let refused =
            report_absent_revision(&emulator, Reporter::Read, &function_id, ABSENT_REVISION_ID, 0)
                .await;
        assert_eq!(
            refused.status, 404,
            "case {function_id}: expected 404, got {} with {:?}",
            refused.status, refused.body
        );
        let expected = absent_function_message(&function_id);
        assert_eq!(
            refused.string("message"),
            Some(expected.clone()),
            "case {function_id}: expected {expected:?}, got {:?}",
            refused.string("message")
        );
    }
}
