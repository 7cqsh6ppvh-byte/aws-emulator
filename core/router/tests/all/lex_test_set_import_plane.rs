// SPDX-License-Identifier: CC0-1.0

//! The Lex Models V2 TEST SET import plane, across the two services it spans.
//!
//! RULE under test: **`StartImport` serves every `resourceSpecification` the model
//! declares** — `501 NotImplemented` is not a modelled outcome of it for any of them — and a
//! `testSetImportResourceSpecification` is served by reading the CSV its
//! `importInputLocation` names in the caller's own Amazon S3 bucket and creating the test set
//! out of it: the job settles `Completed` reporting the set it created, and the set a read
//! then serves holds one turn per row of that file.
//!
//! Only a cross-service suite can pin this: the test set is Amazon Lex's and the file it is
//! built from is the object store's, so what the import reads is observable only where both
//! are mounted on one engine and the CSV is really staged.
//!
//! The rows differ along what the rule generalises over: how many turns the file carries,
//! whether its rows name the conversation they belong to, whether they carry expected slot
//! values, how its header is spelled, and the modality the import states — and, for the
//! refusals, WHY no test set could be built (nothing staged at the named location, a file
//! carrying no turn at all).
//!
//! Beside it, two rules the same plane states:
//!
//! * the test set an import creates is a real resource of this control plane: it is renamed
//!   by `UpdateTestSet` and what `DescribeTestSet` and `ListTestSets` serve afterwards is
//!   the new name, a rename onto a name another set carries is refused, and a `DeleteTestSet`
//!   leaves nothing to read;
//! * a read of an IMPORT that does not exist states the sentence AWS words for that read
//!   (`Unable to describe the specified Resource because it couldn't be found`), while the
//!   bot-scoped reads keep this service's own crate-wide sentence — one read's wording is
//!   not every read's.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, which is the Region the import reads its
/// input location in.
const REGION: &str = "us-east-1";

/// The host a Lex Models V2 request carries.
const LEX_HOST: &str = "models-v2-lex.us-east-1.amazonaws.com";

/// `CreateUploadUrl`'s URI (`POST /createuploadurl`).
const UPLOAD_URL_URI: &str = "/createuploadurl";

/// `StartImport`'s URI (`PUT /imports`); `DescribeImport` is `GET /imports/{importId}`.
const IMPORTS_URI: &str = "/imports";

/// `ListTestSets`'s URI (`POST /testsets`); a test set's own is `/testsets/{testSetId}`.
const TEST_SETS_URI: &str = "/testsets";

/// The bucket the staged test-set files live in, created by this suite as a caller creates
/// its own.
const INPUT_BUCKET: &str = "lex-test-set-input";

/// An IAM role ARN satisfying the modelled `RoleArn` (len 32..2048, pattern
/// `^arn:aws:iam::[0-9]{12}:role/.*$`).
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/lex-test-workbench";

/// How long a poll for a due status transition may run before the test gives up. Generous
/// on purpose: the loop waits for the CONDITION, and only a host that never applies the
/// transition at all runs it out.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// One emulator holding Lex Models V2 and the object store its imports read, on ONE shared
/// engine, exactly as the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are verified by the emulator, never by a service; these cases are about
    // what the import reads and what the reads then serve, so they sign with a fixed scope
    // and verify nothing.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 credential scope naming `signing_name`, which is how the router picks the
/// service that claims the request.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One Lex Models V2 call, answered with the status and the parsed body.
async fn lex(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |body| {
        bytes::Bytes::from(serde_json::to_vec(&body).expect("the test body serializes"))
    });
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", LEX_HOST)
        .header("authorization", authorization("lex"))
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One object-store write, as a caller staging a file makes it: the bucket, then the object.
async fn s3_put(router: &MultiServiceRouter, path: &str, body: &[u8]) -> u16 {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .header("content-length", body.len().to_string())
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// Stage `csv` at `key` of the suite's own bucket, creating that bucket first.
async fn staged(router: &MultiServiceRouter, key: &str, csv: &str) {
    let created = s3_put(router, &format!("/{INPUT_BUCKET}"), b"").await;
    assert!(
        created == 200 || created == 409,
        "expected the input bucket to be there, got {created}"
    );
    let stored = s3_put(router, &format!("/{INPUT_BUCKET}/{key}"), csv.as_bytes()).await;
    assert_eq!(
        stored, 200,
        "expected the staged test set file to be stored, got {stored}"
    );
}

/// A member of a JSON object, or `Null` where it carries none.
fn member(value: &Value, name: &str) -> Value {
    value.get(name).cloned().unwrap_or(Value::Null)
}

/// A string member of a JSON object, or the empty string where it carries none.
fn text(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The error code a refusal states.
fn error_code(refused: &Value) -> String {
    text(refused, "__type")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `importId` `CreateUploadUrl` issues, which `StartImport` is started under.
async fn issued_import_id(router: &MultiServiceRouter, case: &str) -> String {
    let (status, issued) = lex(router, "POST", UPLOAD_URL_URI, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateUploadUrl to answer 200, got {status} {issued:?}"
    );
    text(&issued, "importId")
}

/// The `testSetImportResourceSpecification` of one import.
fn test_set_import(name: &str, modality: &str, key: &str) -> Value {
    json!({
        "testSetImportResourceSpecification": {
            "testSetName": name,
            "roleArn": ROLE_ARN,
            "modality": modality,
            "storageLocation": {
                "s3BucketName": INPUT_BUCKET,
                "s3Path": format!("stored/{name}"),
            },
            "importInputLocation": {
                "s3BucketName": INPUT_BUCKET,
                "s3Path": key,
            },
            "testSetTags": { "owner": "test-workbench" },
        },
    })
}

/// Start one import and answer the status and body of the answer.
async fn start_import(
    router: &MultiServiceRouter,
    import_id: &str,
    specification: Value,
) -> (u16, Value) {
    lex(
        router,
        "PUT",
        IMPORTS_URI,
        Some(json!({
            "importId": import_id,
            "resourceSpecification": specification,
            "mergeStrategy": state::MERGE_STRATEGY_FAIL_ON_CONFLICT,
        })),
    )
    .await
}

/// Read the import back until it has reached a terminal status, or the deadline passes, and
/// answer the response that reported it.
///
/// The transition the clock owes is materialised by the next read, so this looks AGAIN
/// rather than waiting a fixed time for it.
async fn settled_import(router: &MultiServiceRouter, case: &str, import_id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            lex(router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeImport to answer 200, got {status} {described:?}"
        );
        if text(&described, "importStatus") != state::IMPORT_STATUS_IN_PROGRESS {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected import {import_id} to settle, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Read the test set back until it is no longer importing, and answer what the read
/// reported.
async fn ready_test_set(router: &MultiServiceRouter, case: &str, test_set_id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) = lex(
            router,
            "GET",
            &format!("{TEST_SETS_URI}/{test_set_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeTestSet to answer 200, got {status} {described:?}"
        );
        if text(&described, "status") != state::TEST_SET_STATUS_IMPORTING {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected test set {test_set_id} to become ready, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The turns `ListTestSetRecords` serves for one test set, every page of them.
async fn listed_records(
    router: &MultiServiceRouter,
    case: &str,
    test_set_id: &str,
    page_size: Option<i64>,
) -> Vec<Value> {
    let mut records = Vec::new();
    let mut next_token = Value::Null;
    loop {
        let mut body = json!({});
        if let Some(page_size) = page_size {
            body["maxResults"] = json!(page_size);
        }
        if let Some(token) = next_token.as_str() {
            body["nextToken"] = json!(token);
        }
        let (status, listed) = lex(
            router,
            "POST",
            &format!("{TEST_SETS_URI}/{test_set_id}/records"),
            Some(body),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListTestSetRecords to answer 200, got {status} {listed:?}"
        );
        let page = member(&listed, "testSetRecords");
        records.extend(page.as_array().cloned().unwrap_or_default());
        next_token = member(&listed, "nextToken");
        if next_token.as_str().is_none() {
            return records;
        }
        assert!(
            records.len() <= state::MAX_TEST_SET_RECORDS,
            "case {case:?}: the paging must terminate, got {} records",
            records.len()
        );
    }
}

/// One row of the import table: the file staged, what the import states, and the turns the
/// test set must then hold.
struct Imported {
    case: &'static str,
    /// The CSV staged in the caller's bucket, header row first.
    csv: &'static str,
    test_set_name: &'static str,
    modality: &'static str,
    /// One expectation per turn, in the order the file lays them out:
    /// `(conversationId, turnNumber, agent prompt or user utterance, expected intent)`.
    turns: &'static [(Option<&'static str>, Option<i64>, &'static str, &'static str)],
}

/// Every row of the import table. The header spellings differ on purpose: the columns of a
/// prepared test set file are matched by name, ignoring case and anything that is not a
/// letter or a digit, so one file may write `Expected Output Intent` and another
/// `expected_output_intent`.
const IMPORTS: &[Imported] = &[
    Imported {
        case: "one user turn, in no conversation",
        csv: "Source,Input,Expected Output Intent\nUser,I would like to order flowers,OrderFlowers\n",
        test_set_name: "SingleTurnSet",
        modality: "Text",
        turns: &[(None, None, "I would like to order flowers", "OrderFlowers")],
    },
    Imported {
        case: "three turns of one conversation, the agent's among them",
        csv: "Line #,Conversation Id,Source,Input,Expected Output Intent\n\
              1,c-1,Agent,What can I help you with?,\n\
              2,c-1,User,I would like to order flowers,OrderFlowers\n\
              3,c-1,User,Roses please,OrderFlowers\n",
        test_set_name: "ConversationSet",
        modality: "Text",
        turns: &[
            (Some("c-1"), Some(0), "What can I help you with?", ""),
            (
                Some("c-1"),
                Some(1),
                "I would like to order flowers",
                "OrderFlowers",
            ),
            (Some("c-1"), Some(2), "Roses please", "OrderFlowers"),
        ],
    },
    Imported {
        case: "two conversations, each numbered from its own first turn",
        csv: "Conversation Id,Source,Input,Expected Output Intent\n\
              c-1,User,Order flowers,OrderFlowers\n\
              c-2,User,Cancel my order,CancelOrder\n\
              c-1,User,Roses,OrderFlowers\n",
        test_set_name: "TwoConversationSet",
        modality: "Audio",
        turns: &[
            (Some("c-1"), Some(0), "Order flowers", "OrderFlowers"),
            (Some("c-2"), Some(0), "Cancel my order", "CancelOrder"),
            (Some("c-1"), Some(1), "Roses", "OrderFlowers"),
        ],
    },
    Imported {
        case: "a header spelled without separators, and expected slot values beside it",
        csv: "conversation_id,source,input,expected_output_intent,FlowerType\n\
              c-9,User,I want roses,OrderFlowers,roses\n",
        test_set_name: "SlotValueSet",
        modality: "Text",
        turns: &[(Some("c-9"), Some(0), "I want roses", "OrderFlowers")],
    },
];

/// An import of a test set reads the CSV its `importInputLocation` names and creates the
/// test set out of it: the job completes reporting the set, and the set holds one turn per
/// row of that file.
#[tokio::test]
async fn a_test_set_import_creates_the_test_set_the_staged_file_defines() {
    let router = emulator();
    for case in IMPORTS {
        let name = case.case;
        let key = format!("input/{}.csv", case.test_set_name);
        staged(&router, &key, case.csv).await;
        let import_id = issued_import_id(&router, name).await;
        let specification = test_set_import(case.test_set_name, case.modality, &key);
        let (status, started) = start_import(&router, &import_id, specification.clone()).await;        assert_eq!(
            (status, text(&started, "importStatus")),
            (202, state::IMPORT_STATUS_IN_PROGRESS.to_string()),
            "case {name:?}: expected StartImport to answer 202 in progress, got {status} \
             {started:?}"
        );
        assert_eq!(
            member(&started, "resourceSpecification"),
            specification,
            "case {name:?}: StartImport must report back what it was started with, got \
             {started:?}"
        );

        // The job settles Completed and reports the test set it created.
        let described = settled_import(&router, name, &import_id).await;
        assert_eq!(
            (
                text(&described, "importStatus"),
                member(&described, "failureReasons")
            ),
            (state::IMPORT_STATUS_COMPLETED.to_string(), Value::Null),
            "case {name:?}: an import that was applied must complete without a reason for a \
             failure that did not happen, got {described:?}"
        );
        let test_set_id = text(&described, "importedResourceId");
        assert!(
            test_set_id.len() == 10 && test_set_id.chars().all(|c| c.is_ascii_alphanumeric()),
            "case {name:?}: the importedResourceId must be the modelled test set id, got \
             {test_set_id:?}"
        );
        assert_eq!(
            text(&described, "importedResourceName"),
            case.test_set_name,
            "case {name:?}: the import must report the name it was asked for, got {described:?}"
        );

        // And the test set it created is what a read of this service serves.
        let read = ready_test_set(&router, name, &test_set_id).await;
        assert_eq!(
            (
                text(&read, "status"),
                text(&read, "testSetName"),
                text(&read, "modality"),
                text(&read, "roleArn"),
                member(&read, "numTurns"),
            ),
            (
                state::TEST_SET_STATUS_READY.to_string(),
                case.test_set_name.to_string(),
                case.modality.to_string(),
                ROLE_ARN.to_string(),
                json!(case.turns.len()),
            ),
            "case {name:?}: the test set must carry what the import stated and one turn per \
             row of the file, got {read:?}"
        );

        // One record per row, in the order the file laid them out.
        let records = listed_records(&router, name, &test_set_id, None).await;
        assert_eq!(
            records.len(),
            case.turns.len(),
            "case {name:?}: expected one record per row of the file, got {records:?}"
        );
        for (index, (conversation, turn_number, said, intent)) in case.turns.iter().enumerate() {
            let record = &records[index];
            assert_eq!(
                member(record, "recordNumber"),
                json!(index + 1),
                "case {name:?}: record {index} must carry its position in the file, got \
                 {record:?}"
            );
            assert_eq!(
                (
                    record.get("conversationId").and_then(Value::as_str),
                    record.get("turnNumber").and_then(Value::as_i64),
                ),
                (*conversation, *turn_number),
                "case {name:?}: record {index} must carry the conversation and turn the file \
                 states, got {record:?}"
            );
            let turn = member(record, "turnSpecification");
            if intent.is_empty() {
                // A row the file says is the AGENT's is an agent turn carrying its prompt.
                assert_eq!(
                    text(&member(&turn, "agentTurn"), "agentPrompt"),
                    said.to_string(),
                    "case {name:?}: record {index} must be the agent turn the file states, \
                     got {turn:?}"
                );
                continue;
            }
            let user = member(&turn, "userTurn");
            assert_eq!(
                (
                    text(
                        &member(&member(&user, "input"), "utteranceInput"),
                        "textInput"
                    ),
                    text(&member(&member(&user, "expected"), "intent"), "name"),
                ),
                (said.to_string(), intent.to_string()),
                "case {name:?}: record {index} must be the user turn the file states, got \
                 {turn:?}"
            );
        }
    }
}

/// The WIDTH one import reads is bounded as explicitly as its length is: a file naming at
/// most [`state::MAX_TEST_SET_COLUMNS`] columns is read, and one naming a single column more
/// is refused with the job reporting why — so the work one request can ask for stays
/// proportional to the bytes it was allowed to stage.
///
/// The rows are the published bound and one past it, which is what a bound generalises over.
#[tokio::test]
async fn a_test_set_file_wider_than_one_import_reads_is_refused() {
    let router = emulator();
    // The four columns a test set is prepared with, and one per expected slot value.
    let prepared = ["Conversation Id", "Source", "Input", "Expected Output Intent"];
    let file = |columns: usize| {
        let slots: Vec<String> = (prepared.len()..columns)
            .map(|at| format!("Slot{at}"))
            .collect();
        let header = prepared
            .iter()
            .map(|column| (*column).to_string())
            .chain(slots.iter().cloned())
            .collect::<Vec<String>>()
            .join(",");
        let row = ["c-1", "User", "Order flowers", "OrderFlowers"]
            .iter()
            .map(|cell| (*cell).to_string())
            .chain(slots.iter().map(|_| "roses".to_string()))
            .collect::<Vec<String>>()
            .join(",");
        format!("{header}\n{row}\n")
    };

    // (case, the columns the file names, whether the import must apply it)
    let cases: [(&str, usize, bool); 2] = [
        ("a file naming exactly the columns one import reads", state::MAX_TEST_SET_COLUMNS, true),
        ("a file naming one column more", state::MAX_TEST_SET_COLUMNS + 1, false),
    ];
    for (case, columns, applied) in cases {
        let key = format!("input/width-{columns}.csv");
        staged(&router, &key, &file(columns)).await;
        let import_id = issued_import_id(&router, case).await;
        let (status, started) = start_import(
            &router,
            &import_id,
            test_set_import(&format!("WidthSet{columns}"), "Text", &key),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected StartImport to record the job, got {status} {started:?}"
        );
        let described = settled_import(&router, case, &import_id).await;
        let expected = if applied {
            state::IMPORT_STATUS_COMPLETED
        } else {
            state::IMPORT_STATUS_FAILED
        };
        assert_eq!(
            text(&described, "importStatus"),
            expected,
            "case {case:?}: a file of {columns} columns must {}, got {described:?}",
            if applied { "be read" } else { "be refused" }
        );
        if applied {
            // What it read is the file's own width: the one row carries a value for every
            // slot column the header named.
            let records = listed_records(&router, case, &text(&described, "importedResourceId"), None)
                .await;
            let slots = member(
                &member(
                    &member(
                        &member(&records[0], "turnSpecification"),
                        "userTurn",
                    ),
                    "expected",
                ),
                "intent",
            );
            let slots = member(&slots, "slots");
            assert_eq!(
                slots.as_object().map(serde_json::Map::len),
                Some(columns - prepared.len()),
                "case {case:?}: the turn must carry one expected slot value per slot column, \
                 got {slots:?}"
            );
        }
    }
}

/// One row of the refusal table: the file staged — where one is staged at all — and why no
/// test set can be built out of it.
struct Refused {
    case: &'static str,
    /// The CSV staged at the location the import names, or `None` to stage nothing there.
    csv: Option<&'static str>,
    test_set_name: &'static str,
}

/// Every row of the refusal table: what the import points at cannot be read as a test set.
const REFUSALS: &[Refused] = &[
    Refused {
        case: "nothing staged at the location the import names",
        csv: None,
        test_set_name: "AbsentFileSet",
    },
    Refused {
        case: "a file naming its columns and carrying no turn under them",
        csv: Some("Conversation Id,Source,Input,Expected Output Intent\n"),
        test_set_name: "NoTurnSet",
    },
    Refused {
        case: "a file whose first row names none of the columns a test set is prepared with",
        csv: Some("alpha,beta\nvalue,other\n"),
        test_set_name: "NoColumnSet",
    },
];

/// An import whose input location cannot be read as a test set leaves the store untouched:
/// the job settles `Failed` reporting why, and no test set is created for it.
#[tokio::test]
async fn a_test_set_import_that_cannot_be_read_reports_why_and_creates_nothing() {
    let router = emulator();
    for case in REFUSALS {
        let name = case.case;
        let key = format!("input/{}.csv", case.test_set_name);
        if let Some(csv) = case.csv {
            staged(&router, &key, csv).await;
        }
        let import_id = issued_import_id(&router, name).await;
        let (status, started) = start_import(
            &router,
            &import_id,
            test_set_import(case.test_set_name, "Text", &key),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {name:?}: expected StartImport to record the job, got {status} {started:?}"
        );

        let described = settled_import(&router, name, &import_id).await;
        let reasons = member(&described, "failureReasons");
        assert_eq!(
            text(&described, "importStatus"),
            state::IMPORT_STATUS_FAILED,
            "case {name:?}: an import that could not be applied must report the failure, got \
             {described:?}"
        );
        assert!(
            reasons
                .as_array()
                .is_some_and(|reasons| !reasons.is_empty()),
            "case {name:?}: a failed import must report why, got {described:?}"
        );
        assert_eq!(
            member(&described, "importedResourceId"),
            Value::Null,
            "case {name:?}: a failed import must report no resource it did not create, got \
             {described:?}"
        );

        // And no test set is there under the name the import asked for.
        let (status, listed) = lex(&router, "POST", TEST_SETS_URI, Some(json!({}))).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected ListTestSets to answer 200, got {status} {listed:?}"
        );
        let named = member(&listed, "testSets")
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .any(|summary| text(summary, "testSetName") == case.test_set_name);
        assert!(
            !named,
            "case {name:?}: a failed import must leave no test set named {:?}, got {listed:?}",
            case.test_set_name
        );
    }
}

/// The test set an import created is a resource of this control plane: it is renamed, the
/// reads serve the new name, a rename onto a name another set carries is refused, the
/// records page, and a delete leaves nothing to read.
#[tokio::test]
async fn an_imported_test_set_is_renamed_paged_and_deleted() {
    let router = emulator();
    let case = "the imported test set";
    let csv = "Conversation Id,Source,Input,Expected Output Intent\n\
               c-1,User,Order flowers,OrderFlowers\n\
               c-1,User,Roses,OrderFlowers\n\
               c-1,User,Three of them,OrderFlowers\n";
    staged(&router, "input/renamed.csv", csv).await;
    staged(&router, "input/other.csv", csv).await;

    let first = issued_import_id(&router, case).await;
    let (status, _) = start_import(
        &router,
        &first,
        test_set_import("RenamedSet", "Text", "input/renamed.csv"),
    )
    .await;
    assert_eq!(status, 202, "expected the first import to be recorded");
    let test_set_id = text(&settled_import(&router, case, &first).await, "importedResourceId");
    let second = issued_import_id(&router, case).await;
    let (status, _) = start_import(
        &router,
        &second,
        test_set_import("OtherSet", "Text", "input/other.csv"),
    )
    .await;
    assert_eq!(status, 202, "expected the second import to be recorded");
    let other_id = text(
        &settled_import(&router, case, &second).await,
        "importedResourceId",
    );
    assert_ne!(
        test_set_id, other_id,
        "each import must create its own test set, got {test_set_id:?} twice"
    );

    // The records page: a listing asked for one turn at a time serves every one of them
    // across its pages, in the same order.
    let whole = listed_records(&router, case, &test_set_id, None).await;
    let paged = listed_records(&router, case, &test_set_id, Some(1)).await;
    assert_eq!(
        (whole.len(), paged),
        (3, whole.clone()),
        "the paged listing must serve the same turns in the same order, got {whole:?}"
    );

    // A rename is what the reads serve afterwards.
    let (status, renamed) = lex(
        &router,
        "PUT",
        &format!("{TEST_SETS_URI}/{test_set_id}"),
        Some(json!({ "testSetName": "RenamedSetV2", "description": "the renamed set" })),
    )
    .await;
    assert_eq!(
        (status, text(&renamed, "testSetName")),
        (200, "RenamedSetV2".to_string()),
        "expected UpdateTestSet to answer the new name, got {status} {renamed:?}"
    );
    assert_eq!(
        (
            member(&renamed, "numTurns"),
            text(&renamed, "modality"),
            text(&renamed, "status")
        ),
        (
            json!(3),
            "Text".to_string(),
            state::TEST_SET_STATUS_READY.to_string()
        ),
        "a rename must leave the turns, the modality and the status the import gave it, got \
         {renamed:?}"
    );
    let (status, described) = lex(
        &router,
        "GET",
        &format!("{TEST_SETS_URI}/{test_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        (status, text(&described, "testSetName")),
        (200, "RenamedSetV2".to_string()),
        "expected DescribeTestSet to serve the new name, got {status} {described:?}"
    );
    let (status, listed) = lex(&router, "POST", TEST_SETS_URI, Some(json!({}))).await;
    let names: Vec<String> = member(&listed, "testSets")
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|summary| text(summary, "testSetName"))
        .collect();
    assert_eq!(
        (status, names),
        (200, vec!["OtherSet".to_string(), "RenamedSetV2".to_string()]),
        "expected ListTestSets to serve both sets under their current names, got {listed:?}"
    );

    // A rename onto a name another set carries is refused, and changes nothing.
    let (status, refused) = lex(
        &router,
        "PUT",
        &format!("{TEST_SETS_URI}/{test_set_id}"),
        Some(json!({ "testSetName": "OtherSet" })),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused)),
        (409, "ConflictException".to_string()),
        "expected a rename onto a taken name to be refused, got {status} {refused:?}"
    );
    let (_, described) = lex(
        &router,
        "GET",
        &format!("{TEST_SETS_URI}/{test_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        text(&described, "testSetName"),
        "RenamedSetV2",
        "a refused rename must leave the stored name as it was, got {described:?}"
    );

    // And a delete leaves nothing to read, under the sentence this service states for a
    // resource it does not hold.
    let (status, deleted) = lex(
        &router,
        "DELETE",
        &format!("{TEST_SETS_URI}/{test_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "expected DeleteTestSet to answer 204, got {status} {deleted:?}"
    );
    let (status, gone) = lex(
        &router,
        "GET",
        &format!("{TEST_SETS_URI}/{test_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        (status, error_code(&gone)),
        (404, "ResourceNotFoundException".to_string()),
        "expected the deleted test set to be gone, got {status} {gone:?}"
    );
    let (status, again) = lex(
        &router,
        "DELETE",
        &format!("{TEST_SETS_URI}/{test_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        (
            status,
            error_code(&again),
            text(&again, "message")
        ),
        (
            412,
            "PreconditionFailedException".to_string(),
            state::RESOURCE_NOT_FOUND_MESSAGE.to_string()
        ),
        "expected a second delete to be refused as the resource it does not hold, got \
         {status} {again:?}"
    );
}

/// What a read of an IMPORT that does not exist says, and what the bot-scoped reads keep
/// saying.
///
/// RULE: the sentence a 404 states is the one AWS words for THAT read — an import that
/// cannot be found is `Unable to describe the specified Resource because it couldn't be
/// found`, fixed text in its entirety with the `importId` not interpolated — and one read's
/// wording is not every read's, so the bot-scoped reads keep this service's crate-wide
/// sentence.
///
/// The rows differ along what the rule generalises over: the ID the read names (one nothing
/// ever issued, one `CreateUploadUrl` issued but no `StartImport` recorded a job under, and
/// one a recorded import was read back under), and the READ itself (the import read against
/// a bot-scoped one).
#[tokio::test]
async fn an_absent_import_states_the_sentence_for_that_read() {
    let router = emulator();
    // An id `CreateUploadUrl` issued, which no import was ever started under: a well-formed
    // id that reaches the lookup rather than the boundary.
    let issued = issued_import_id(&router, "the issued id").await;
    let cases: [(&str, String); 3] = [
        ("an importId nothing ever issued", "0123456789".to_string()),
        (
            "another importId nothing ever issued",
            "zzzzzzzzzz".to_string(),
        ),
        ("an issued id no import was started under", issued),
    ];
    for (case, import_id) in cases {
        let (status, refused) =
            lex(&router, "GET", &format!("{IMPORTS_URI}/{import_id}"), None).await;
        assert_eq!(
            (
                status,
                error_code(&refused),
                text(&refused, "message")
            ),
            (
                404,
                "ResourceNotFoundException".to_string(),
                state::IMPORT_NOT_FOUND_MESSAGE.to_string()
            ),
            "case {case:?}: the import read must state its own not-found sentence, got \
             {status} {refused:?}"
        );
    }

    // The bot-scoped read keeps this service's crate-wide sentence, which is a different
    // one: the wording belongs to the read, not to the service.
    let (status, refused) = lex(&router, "GET", "/bots/0123456789", None).await;
    assert_eq!(
        (
            status,
            error_code(&refused),
            text(&refused, "message")
        ),
        (
            404,
            "ResourceNotFoundException".to_string(),
            state::RESOURCE_NOT_FOUND_MESSAGE.to_string()
        ),
        "the bot read must keep the crate-wide sentence, got {status} {refused:?}"
    );
    assert_ne!(
        state::IMPORT_NOT_FOUND_MESSAGE,
        state::RESOURCE_NOT_FOUND_MESSAGE,
        "the two sentences are the point of this suite: they must differ"
    );
}

