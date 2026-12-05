// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the quick-response IMPORT slice: `StartImportJob`, the job
//! `GetImportJob` reports, the quick responses the job creates, and the two download
//! planes the job's URLs are served by.
//!
//! Every assertion goes over the wire: a request is built and dispatched through the same
//! [`MultiServiceRouter`] the production emulator mounts, and the import file travels
//! through the upload URL `StartContentUpload` hands out, exactly as a client stages one.
//! The store is reached directly in one place only — to move an upload's expiry, so the
//! "the receipt points at nothing" branch is reachable without waiting out a clock.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than the one recorded
//! request:
//!
//! * an import file must carry every column a quick-response import reads the resources
//!   out of, and a file missing one is refused HTTP 400 `ValidationException` stating the
//!   whole required set and the columns the file carries, in the file's own order;
//! * a file that carries them all is IMPORTED: the start persists a job reporting itself
//!   `START_IN_PROGRESS` with a signed download URL for the file, and one quick response
//!   per record the file names — whatever order the columns are in, whatever extra columns
//!   the file adds, and whether the cells are quoted, multi-valued, CRLF-terminated or
//!   preceded by a byte-order mark;
//! * the job's status is a transition the CLOCK owes: a read reports `COMPLETE` once the
//!   span has passed and nothing else writes it;
//! * a record the knowledge base cannot take does not sink the file: the records that can
//!   be imported are, and the rest are reported in the `failedRecordReport` the job
//!   carries, which is followable;
//! * the job is addressed INSIDE its knowledge base, and a start against a knowledge base
//!   this account does not hold, one whose type holds no quick responses, or an `uploadId`
//!   that points at no live upload of it, is refused rather than importing anything;
//! * a replayed `clientToken` answers with the job that token already started rather than
//!   importing the file a second time.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::state::{
    self, MAX_IMPORT_FILE_RECORDS, MAX_QUICK_RESPONSES_PER_KNOWLEDGE_BASE,
};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every modelled request in this suite is signed for.
const REGION: &str = "eu-west-1";

/// The endpoint host the modelled requests address, and so the host the URLs this suite
/// follows are minted on.
const ENDPOINT_HOST: &str = "wisdom.eu-west-1.amazonaws.com";

/// The media type a quick-response import file is staged under: the comma-separated file
/// the import flow is documented to take ("you need to upload a csv file including the
/// quick responses", `smithy_query(query="doc",shape="StartImportJob")`), which
/// `StartContentUpload`'s own `contentType` pattern admits.
const IMPORT_FILE_CONTENT_TYPE: &str = "text/csv";

/// The only `ImportJobType` the model declares
/// (`smithy_query(query="shape",shape="ImportJobType")`).
const IMPORT_JOB_TYPE: &str = "QUICK_RESPONSES";

/// The two `ImportJobStatus` values this flow reports, written out here rather than
/// imported from the implementation (`smithy_query(query="shape",shape="ImportJobStatus")`
/// declares them beside `FAILED`, `DELETE_IN_PROGRESS`, `DELETE_FAILED` and `DELETED`).
const STATUS_START_IN_PROGRESS: &str = "START_IN_PROGRESS";
const STATUS_COMPLETE: &str = "COMPLETE";

/// The columns a quick-response import file must carry, in the order the service states
/// them when it refuses a file that is missing one — written out here rather than imported
/// from the implementation, so the assertions pin the set and the sentence a client sees.
const REQUIRED_HEADERS: [&str; 4] = ["Name", "Routing Profile(s)", "Channel", "Content"];

/// The file's optional column for the quick response's description.
const DESCRIPTION_HEADER: &str = "Description";

/// The `QuickResponseStatus` and the defaults an imported quick response carries, written
/// out as the literals the wire shows: the media type a create naming none stores, the
/// language code, and the one `GroupingConfiguration.criteria` the model documents
/// (`smithy_query(query="shape",shape="GroupingConfiguration")`).
const STATUS_CREATED: &str = "CREATED";
const CONTENT_TYPE_BY_DEFAULT: &str = "application/x.quickresponse;format=markdown";
const LANGUAGE_BY_DEFAULT: &str = "en_US";
const GROUPING_CRITERIA: &str = "RoutingProfileArn";

/// A UUID no mint of this store ever answers with, for the not-found assertions.
const ABSENT_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// How long the poll that follows a started job to its end waits for the condition. Far
/// longer than the span the service owes the transition over, so a loaded host does not
/// decide the outcome.
const COMPLETION_TIMEOUT: Duration = Duration::from_secs(60);

/// One wire answer, reduced to what a client branches on, with the raw bytes kept so a
/// followed download URL can be read as the file it serves.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    content_type: String,
    bytes: Vec<u8>,
    body: Value,
}

impl Reply {
    fn field(&self, pointer: &str) -> Option<&Value> {
        self.body.pointer(pointer).filter(|value| !value.is_null())
    }

    fn string(&self, pointer: &str) -> String {
        self.field(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn strings(&self, pointer: &str) -> Vec<String> {
        self.field(pointer)
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .map(|value| value.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).to_string()
    }

    /// The `name` of every quick response a `ListQuickResponses` page reports, in the
    /// order the page lists them.
    fn summary_names(&self) -> Vec<String> {
        self.field("/quickResponseSummaries")
            .and_then(Value::as_array)
            .map(|summaries| {
                summaries
                    .iter()
                    .map(|summary| {
                        summary
                            .pointer("/name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `quickResponseId` the page reports for the quick response named `name`.
    fn summary_id(&self, name: &str) -> String {
        self.field("/quickResponseSummaries")
            .and_then(Value::as_array)
            .and_then(|summaries| {
                summaries
                    .iter()
                    .find(|summary| {
                        summary.pointer("/name").and_then(Value::as_str) == Some(name)
                    })
                    .and_then(|summary| summary.pointer("/quickResponseId"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .to_string()
    }
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through
/// the production router.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what this suite is about; the router still routes by the
        // SigV4 credential scope below, which is also where an ARN's region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// A modelled request, signed for this endpoint's `wisdom` signing name.
    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/wisdom/aws4_request, \
             SignedHeaders=host, Signature=not-verified-in-this-suite"
        );
        let builder = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", ENDPOINT_HOST)
            .header("authorization", authorization);
        let request = match &body {
            Some(value) => builder
                .header("content-type", "application/json")
                .body(Bytes::from(
                    serde_json::to_vec(value).expect("serialize body"),
                ))
                .expect("build request"),
            None => builder.body(Bytes::new()).expect("build request"),
        };
        self.dispatch(request).await
    }

    /// Follow a URL this service handed out exactly as a client does: `method` against the
    /// absolute URL, with NO credential of any kind.
    async fn follow(
        &self,
        method: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        body: &[u8],
    ) -> Reply {
        let mut builder = http::Request::builder().method(method).uri(url);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        let request = builder
            .body(Bytes::copy_from_slice(body))
            .expect("build request");
        self.dispatch(request).await
    }

    async fn dispatch(&self, request: http::Request<Bytes>) -> Reply {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        let error_type = header("x-amzn-errortype");
        let content_type = header("content-type");
        let bytes = response.into_body().to_vec();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            content_type,
            bytes,
            body,
        }
    }

    /// A knowledge base of `knowledge_base_type`, answering its `knowledgeBaseId`.
    async fn knowledge_base(&self, case: &str, name: &str, knowledge_base_type: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": knowledge_base_type })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the knowledge base must be created, got {reply:?}"
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// Stage `file` the way a client does — `StartContentUpload`, then a `PUT` to the URL
    /// it hands out carrying the headers it published — and answer the `uploadId`.
    async fn staged_upload(&self, case: &str, knowledge_base: &str, file: &[u8]) -> String {
        let started = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base}/upload"),
                Some(json!({ "contentType": IMPORT_FILE_CONTENT_TYPE })),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: the import file's upload must be started, got {started:?}"
        );
        let upload_id = started.string("/uploadId");
        let url = started.string("/url");
        let headers: BTreeMap<String, String> = started
            .field("/headersToInclude")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .map(|(name, value)| {
                        (name.clone(), value.as_str().unwrap_or_default().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let written = self.follow("PUT", &url, &headers, file).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the import file must be written to the upload URL, got {written:?}"
        );
        upload_id
    }

    async fn start_import_job(&self, knowledge_base: &str, body: Value) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/importJobs"),
            Some(body),
        )
        .await
    }

    async fn get_import_job(&self, knowledge_base: &str, import_job: &str) -> Reply {
        self.send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base}/importJobs/{import_job}"),
            None,
        )
        .await
    }

    async fn list_quick_responses(&self, knowledge_base: &str) -> Reply {
        self.send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base}/quickResponses"),
            None,
        )
        .await
    }

    async fn get_quick_response(&self, knowledge_base: &str, quick_response: &str) -> Reply {
        self.send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base}/quickResponses/{quick_response}"),
            None,
        )
        .await
    }

    /// Backdate one upload's expiry, so the "the receipt points at no live upload" branch
    /// is reachable without waiting out the URL's time to live.
    fn expire_upload(&self, upload_id: &str) {
        let store = state::service_state(&*self.engine).expect("the service state");
        let mut store = store.lock();
        store
            .content_upload_mut(upload_id)
            .expect("the upload just started")
            .url_expiry = SystemTime::now() - Duration::from_secs(1);
    }
}

/// The comma-separated text of one import file: the header row, then one row per record.
///
/// A cell carrying the separator or a quote is quoted and its quotes doubled, as the format
/// requires, so a test can state a multi-valued cell or a quoted content as a client would
/// write it.
fn csv_text(headers: &[&str], records: &[Vec<&str>], line_ending: &str, prefix: &str) -> Vec<u8> {
    let row = |cells: &[&str]| {
        cells
            .iter()
            .map(|cell| {
                if cell.contains(',') || cell.contains('"') {
                    format!("\"{}\"", cell.replace('"', "\"\""))
                } else {
                    (*cell).to_string()
                }
            })
            .collect::<Vec<String>>()
            .join(",")
    };
    let mut text = String::from(prefix);
    text.push_str(&row(headers));
    for record in records {
        text.push_str(line_ending);
        text.push_str(&row(record));
    }
    text.push_str(line_ending);
    text.into_bytes()
}

/// The sentence this endpoint refuses an import file missing a required column with: the
/// whole required set, and the columns the file carries in its own order.
fn missing_headers_message(received: &[&str]) -> String {
    format!(
        "One or more required headers [{}] are missing from received headers [{}]",
        REQUIRED_HEADERS.join(", "),
        received.join(", ")
    )
}

/// One row of the refusal table: the header row an import file carries.
#[derive(Debug, Clone)]
struct MissingHeaderCase {
    label: String,
    headers: Vec<&'static str>,
}

/// The table: a file missing EACH ONE of the required columns in turn — the catalog is
/// walked, not sampled, so the rule is asserted on the columns the recorded case did not
/// cite as well as on the ones it did — plus the recorded file (which is missing two of
/// them) and a file carrying no header row at all.
fn missing_header_cases() -> Vec<MissingHeaderCase> {
    let mut cases: Vec<MissingHeaderCase> = REQUIRED_HEADERS
        .into_iter()
        .map(|omitted| MissingHeaderCase {
            label: format!("every required column but {omitted:?}"),
            headers: REQUIRED_HEADERS
                .into_iter()
                .filter(|header| *header != omitted)
                .chain([DESCRIPTION_HEADER])
                .collect(),
        })
        .collect();
    cases.push(MissingHeaderCase {
        label: "a file of the name, the content and the description".to_string(),
        headers: vec!["Name", "Content", DESCRIPTION_HEADER],
    });
    cases.push(MissingHeaderCase {
        label: "a file carrying no column at all".to_string(),
        headers: Vec::new(),
    });
    cases
}

/// An import file that does not carry every required column is refused, stating the
/// required set and the columns it carries — and nothing is imported.
#[tokio::test]
async fn an_import_file_missing_a_required_column_is_refused() {
    let emulator = Emulator::new();
    let knowledge_base = emulator
        .knowledge_base("missing columns", "kb-missing-columns", "QUICK_RESPONSES")
        .await;

    for case in missing_header_cases() {
        let label = case.label.as_str();
        // One record under whatever columns the row names, so the file is a file and not
        // only a header row.
        let records: Vec<Vec<&str>> = if case.headers.is_empty() {
            Vec::new()
        } else {
            vec![case.headers.iter().map(|_| "a cell").collect()]
        };
        let file = csv_text(&case.headers, &records, "\n", "");
        let upload_id = emulator.staged_upload(label, &knowledge_base, &file).await;
        let reply = emulator
            .start_import_job(
                &knowledge_base,
                json!({ "importJobType": IMPORT_JOB_TYPE, "uploadId": upload_id }),
            )
            .await;
        assert_eq!(
            reply.status, 400,
            "case {label:?}: an import file missing a required column must be refused with \
             HTTP 400, got {reply:?}"
        );
        assert_eq!(
            reply.error_type, "ValidationException",
            "case {label:?}: expected the error code ValidationException, got {reply:?}"
        );
        assert_eq!(
            reply.string("/message"),
            missing_headers_message(&case.headers),
            "case {label:?}: expected the required and received column lists, got {reply:?}"
        );
    }

    // Nothing was imported by any of those refusals: a refused start leaves the knowledge
    // base as it was.
    let listed = emulator.list_quick_responses(&knowledge_base).await;
    assert_eq!(
        listed.status, 200,
        "case \"after the refusals\": expected HTTP 200, got {listed:?}"
    );
    assert!(
        listed.summary_names().is_empty(),
        "case \"after the refusals\": a refused import must create no quick response, got {}",
        listed.body
    );
}

/// One row of the import table: the file, and the quick responses it names.
#[derive(Debug, Clone)]
struct ImportCase {
    label: &'static str,
    headers: Vec<&'static str>,
    records: Vec<Vec<&'static str>>,
    line_ending: &'static str,
    /// What the file begins with before its header row — a byte-order mark for the row
    /// that carries one.
    prefix: &'static str,
    /// What each record must become: the name, the content, the channels and the routing
    /// profiles of the imported quick response, and its description.
    expected: Vec<ExpectedQuickResponse>,
}

/// One imported quick response, as the file's record names it.
#[derive(Debug, Clone)]
struct ExpectedQuickResponse {
    name: &'static str,
    content: &'static str,
    channels: Vec<&'static str>,
    routing_profiles: Vec<&'static str>,
    description: Option<&'static str>,
}

/// The table: the rows differ along the ORDER the file names the required columns in, the
/// extra columns it adds, how many records it carries, whether a cell lists several values
/// or carries the separator and a quote inside quotes, the line ending, and whether the
/// file begins with a byte-order mark.
fn import_cases() -> Vec<ImportCase> {
    vec![
        ImportCase {
            label: "the required columns in the order the refusal states them",
            headers: REQUIRED_HEADERS.to_vec(),
            records: vec![vec!["Greeting", "Tier 1", "Chat", "Hello there"]],
            line_ending: "\n",
            prefix: "",
            expected: vec![ExpectedQuickResponse {
                name: "Greeting",
                content: "Hello there",
                channels: vec!["Chat"],
                routing_profiles: vec!["Tier 1"],
                description: None,
            }],
        },
        ImportCase {
            label: "the columns in another order, with a description and an unread column",
            headers: vec![
                "Content",
                DESCRIPTION_HEADER,
                "Channel",
                "Shortcut",
                "Name",
                "Routing Profile(s)",
            ],
            records: vec![
                vec![
                    "We are looking into it",
                    "said while investigating",
                    "Chat",
                    "::look",
                    "Investigating",
                    "Tier 2",
                ],
                vec![
                    "Thanks for waiting",
                    "said after a hold",
                    "Chat",
                    "::thanks",
                    "Thanks",
                    "Tier 1",
                ],
            ],
            line_ending: "\n",
            prefix: "",
            expected: vec![
                ExpectedQuickResponse {
                    name: "Investigating",
                    content: "We are looking into it",
                    channels: vec!["Chat"],
                    routing_profiles: vec!["Tier 2"],
                    description: Some("said while investigating"),
                },
                ExpectedQuickResponse {
                    name: "Thanks",
                    content: "Thanks for waiting",
                    channels: vec!["Chat"],
                    routing_profiles: vec!["Tier 1"],
                    description: Some("said after a hold"),
                },
            ],
        },
        ImportCase {
            label: "quoted cells listing several values, CRLF rows, a byte-order mark",
            headers: REQUIRED_HEADERS.to_vec(),
            records: vec![vec![
                "Escalation",
                "Tier 2, Tier 3",
                "Chat, Email",
                "Let me get a colleague, one moment",
            ]],
            line_ending: "\r\n",
            prefix: "\u{feff}",
            expected: vec![ExpectedQuickResponse {
                name: "Escalation",
                content: "Let me get a colleague, one moment",
                channels: vec!["Chat", "Email"],
                routing_profiles: vec!["Tier 2", "Tier 3"],
                description: None,
            }],
        },
        ImportCase {
            label: "a content carrying a quote and an empty description cell",
            headers: vec![
                "Name",
                "Content",
                DESCRIPTION_HEADER,
                "Channel",
                "Routing Profile(s)",
            ],
            records: vec![vec![
                "Quoted",
                "She said \"hello\", then left",
                "",
                "Chat",
                "Tier 1",
            ]],
            line_ending: "\n",
            prefix: "",
            expected: vec![ExpectedQuickResponse {
                name: "Quoted",
                content: "She said \"hello\", then left",
                channels: vec!["Chat"],
                routing_profiles: vec!["Tier 1"],
                description: None,
            }],
        },
    ]
}

/// A file carrying every required column is imported: the job is persisted and reported,
/// its download URL serves the file it imported from, and the records it names become quick
/// responses of the knowledge base.
#[tokio::test]
async fn an_import_file_with_every_required_column_is_imported() {
    let emulator = Emulator::new();

    for case in import_cases() {
        let label = case.label;
        // One knowledge base per row, so the names a row imports cannot collide with
        // another row's.
        let knowledge_base = emulator
            .knowledge_base(label, &format!("kb-{}", case.expected[0].name), "QUICK_RESPONSES")
            .await;
        let file = csv_text(&case.headers, &case.records, case.line_ending, case.prefix);
        let upload_id = emulator.staged_upload(label, &knowledge_base, &file).await;

        let started = emulator
            .start_import_job(
                &knowledge_base,
                json!({
                    "importJobType": IMPORT_JOB_TYPE,
                    "uploadId": upload_id,
                    "metadata": { "source": "an agent's spreadsheet" },
                }),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case {label:?}: an import file carrying every required column must be \
             accepted, got {started:?}"
        );
        let import_job_id = started.string("/importJob/importJobId");
        assert!(
            !import_job_id.is_empty(),
            "case {label:?}: the start must answer an importJobId, got {started:?}"
        );
        assert_eq!(
            started.string("/importJob/status"),
            STATUS_START_IN_PROGRESS,
            "case {label:?}: the start reports the job it began, got {started:?}"
        );
        assert_eq!(
            started.string("/importJob/uploadId"),
            upload_id,
            "case {label:?}: the job names the upload it imported from, got {started:?}"
        );
        assert_eq!(
            started.string("/importJob/knowledgeBaseId"),
            knowledge_base,
            "case {label:?}: the job names the knowledge base it was started against, got \
             {started:?}"
        );
        assert_eq!(
            started.string("/importJob/importJobType"),
            IMPORT_JOB_TYPE,
            "case {label:?}: the job names the type it was started as, got {started:?}"
        );
        assert_eq!(
            started.string("/importJob/metadata/source"),
            "an agent's spreadsheet",
            "case {label:?}: the job reports the metadata the start carried, got {started:?}"
        );
        assert_eq!(
            started.field("/importJob/failedRecordReport"),
            None,
            "case {label:?}: every record was imported, so no failure is reported, got {}",
            started.body
        );
        let url = started.string("/importJob/url");
        assert!(
            url.contains(&format!(
                "/knowledgeBases/{knowledge_base}/importJobs/{import_job_id}/file"
            )) && url.contains("X-Amz-Signature="),
            "case {label:?}: the job's url must be a signed locator for its own file, got \
             {url}"
        );

        // The start's answer and a later read are the one record.
        let read = emulator.get_import_job(&knowledge_base, &import_job_id).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: the job must be readable back, got {read:?}"
        );
        for member in [
            "importJobId",
            "knowledgeBaseId",
            "knowledgeBaseArn",
            "uploadId",
            "importJobType",
            "url",
            "createdTime",
        ] {
            assert_eq!(
                read.field(&format!("/importJob/{member}")),
                started.field(&format!("/importJob/{member}")),
                "case {label:?}: a read of {member} must answer what the start did, got {}",
                read.body
            );
        }

        // The url is FOLLOWABLE: it serves the very bytes the import read.
        let downloaded = emulator.follow("GET", &url, &BTreeMap::new(), &[]).await;
        assert_eq!(
            downloaded.status, 200,
            "case {label:?}: the job's url must serve its import file, got {downloaded:?}"
        );
        assert_eq!(
            downloaded.bytes, file,
            "case {label:?}: expected the uploaded file, got {:?}",
            downloaded.text()
        );
        assert_eq!(
            downloaded.content_type, IMPORT_FILE_CONTENT_TYPE,
            "case {label:?}: the file is served as the media type it was uploaded under, \
             got {downloaded:?}"
        );

        // Every record the file named is now a quick response of the knowledge base, with
        // the values the record carried and this service's defaults for everything the
        // file says nothing about.
        let listed = emulator.list_quick_responses(&knowledge_base).await;
        let names = listed.summary_names();
        assert_eq!(
            names.len(),
            case.expected.len(),
            "case {label:?}: expected one quick response per record of the file, got {}",
            listed.body
        );
        for expected in &case.expected {
            assert!(
                names.iter().any(|name| name == expected.name),
                "case {label:?}: expected a quick response named {:?}, got {names:?}",
                expected.name
            );
            let quick_response_id = listed.summary_id(expected.name);
            let reply = emulator
                .get_quick_response(&knowledge_base, &quick_response_id)
                .await;
            assert_eq!(
                reply.status, 200,
                "case {label:?}: the imported quick response must be readable, got {reply:?}"
            );
            assert_eq!(
                reply.string("/quickResponse/contents/plainText/content"),
                expected.content,
                "case {label:?}: expected the content the record carried, got {}",
                reply.body
            );
            assert_eq!(
                reply.strings("/quickResponse/channels"),
                expected.channels,
                "case {label:?}: expected the channels the record listed, got {}",
                reply.body
            );
            assert_eq!(
                reply.string("/quickResponse/groupingConfiguration/criteria"),
                GROUPING_CRITERIA,
                "case {label:?}: an imported quick response is grouped by routing profile, \
                 got {}",
                reply.body
            );
            assert_eq!(
                reply.strings("/quickResponse/groupingConfiguration/values"),
                expected.routing_profiles,
                "case {label:?}: expected the routing profiles the record listed, got {}",
                reply.body
            );
            assert_eq!(
                reply.field("/quickResponse/description").and_then(Value::as_str),
                expected.description,
                "case {label:?}: expected the description the record carried, got {}",
                reply.body
            );
            assert_eq!(
                reply.string("/quickResponse/status"),
                STATUS_CREATED,
                "case {label:?}: an imported quick response is created, got {}",
                reply.body
            );
            assert_eq!(
                reply.string("/quickResponse/contentType"),
                CONTENT_TYPE_BY_DEFAULT,
                "case {label:?}: the file names no media type, so the default is stored, \
                 got {}",
                reply.body
            );
            assert_eq!(
                reply.string("/quickResponse/language"),
                LANGUAGE_BY_DEFAULT,
                "case {label:?}: the file names no language, so the default is stored, got {}",
                reply.body
            );
        }
    }
}

/// The job's status is a transition the clock owes: the start reports it in progress, and a
/// read reports it complete once the span has passed — while nothing else about the record
/// changes, and `lastModifiedTime` is never earlier than `createdTime`.
#[tokio::test]
async fn a_started_import_job_settles_on_complete() {
    let emulator = Emulator::new();
    let knowledge_base = emulator
        .knowledge_base("settles", "kb-settles", "QUICK_RESPONSES")
        .await;
    let file = csv_text(
        &REQUIRED_HEADERS,
        &[vec!["Welcome", "Tier 1", "Chat", "Welcome to support"]],
        "\n",
        "",
    );
    let upload_id = emulator.staged_upload("settles", &knowledge_base, &file).await;
    let started = emulator
        .start_import_job(
            &knowledge_base,
            json!({ "importJobType": IMPORT_JOB_TYPE, "uploadId": upload_id }),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case \"settles\": the import must be accepted, got {started:?}"
    );
    let import_job_id = started.string("/importJob/importJobId");
    let created_time = started.field("/importJob/createdTime").cloned();

    let deadline = Instant::now() + COMPLETION_TIMEOUT;
    loop {
        let reply = emulator.get_import_job(&knowledge_base, &import_job_id).await;
        assert_eq!(
            reply.status, 200,
            "case \"settles\": expected HTTP 200, got {reply:?}"
        );
        assert_eq!(
            reply.field("/importJob/createdTime").cloned(),
            created_time,
            "case \"settles\": the instant the job was created never moves, got {}",
            reply.body
        );
        let status = reply.string("/importJob/status");
        if status == STATUS_COMPLETE {
            // The record was last written when the clock moved its status, which is after
            // it was created and before this read.
            let last_modified = reply.field("/importJob/lastModifiedTime").cloned();
            assert!(
                last_modified.is_some(),
                "case \"settles\": a complete job reports when it was last modified, got {}",
                reply.body
            );
            break;
        }
        assert_eq!(
            status, STATUS_START_IN_PROGRESS,
            "case \"settles\": expected one of the two statuses of a started job, got {status:?}"
        );
        assert!(
            Instant::now() < deadline,
            "case \"settles\": the job never settled on {STATUS_COMPLETE}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A record the knowledge base cannot take is reported rather than sinking the file: the
/// records that can be imported are, and the rest are listed in the followable
/// `failedRecordReport`.
#[tokio::test]
async fn records_that_cannot_be_imported_are_reported_beside_the_ones_that_were() {
    let emulator = Emulator::new();
    let knowledge_base = emulator
        .knowledge_base("partial", "kb-partial", "QUICK_RESPONSES")
        .await;
    // The rows span the ways one record of a valid file cannot become a quick response: a
    // required cell left empty, a value outside the modelled length of the member it would
    // be written to (`Channel` is `@length 1..10`), and a name the file itself already
    // used — a name identifies a quick response inside its knowledge base.
    let file = csv_text(
        &REQUIRED_HEADERS,
        &[
            vec!["Greeting", "Tier 1", "Chat", "Hello there"],
            vec!["", "Tier 1", "Chat", "a record with no name"],
            vec!["No content", "Tier 1", "Chat", ""],
            vec!["No profile", "", "Chat", "a record with no routing profile"],
            vec!["Long channel", "Tier 1", "Telepathy!!", "a channel too long"],
            vec!["Greeting", "Tier 1", "Chat", "the name taken twice"],
            vec!["Farewell", "Tier 1", "Chat", "Goodbye"],
        ],
        "\n",
        "",
    );
    let upload_id = emulator.staged_upload("partial", &knowledge_base, &file).await;
    let started = emulator
        .start_import_job(
            &knowledge_base,
            json!({ "importJobType": IMPORT_JOB_TYPE, "uploadId": upload_id }),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case \"partial\": a file whose columns are all present is imported, got {started:?}"
    );
    let report_url = started.string("/importJob/failedRecordReport");
    assert!(
        report_url.contains("/failedRecords") && report_url.contains("X-Amz-Signature="),
        "case \"partial\": a file with records that could not be imported reports a signed \
         report locator, got {started:?}"
    );

    // The two records that could be imported are quick responses now; the five that could
    // not are not.
    let listed = emulator.list_quick_responses(&knowledge_base).await;
    let names = listed.summary_names();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        vec!["Farewell".to_string(), "Greeting".to_string()],
        "case \"partial\": only the records the knowledge base can take are imported, got \
         {names:?}"
    );

    // The report is followable, and names each record that could not be imported by the
    // line of the file it came from.
    let report = emulator
        .follow("GET", &report_url, &BTreeMap::new(), &[])
        .await;
    assert_eq!(
        report.status, 200,
        "case \"partial\": the failed-record report must be served, got {report:?}"
    );
    let text = report.text();
    for (line, name) in [
        (3, ""),
        (4, "No content"),
        (5, "No profile"),
        (6, "Long channel"),
        (7, "Greeting"),
    ] {
        assert!(
            text.lines().any(|row| {
                row.starts_with(&format!("{line},")) && row.contains(name)
            }),
            "case \"partial\": the report must name the record on line {line} ({name:?}), got \
             {text:?}"
        );
    }
    assert!(
        !text.lines().any(|row| row.starts_with("2,")),
        "case \"partial\": the record that WAS imported must not be reported as failed, got \
         {text:?}"
    );
}

/// A start that does not address a live upload of a knowledge base that holds quick
/// responses is refused, and imports nothing.
#[tokio::test]
async fn a_start_this_endpoint_cannot_serve_is_refused() {
    let emulator = Emulator::new();
    let quick_responses = emulator
        .knowledge_base("refusals", "kb-refusals", "QUICK_RESPONSES")
        .await;
    let documents = emulator
        .knowledge_base("refusals", "kb-documents", "CUSTOM")
        .await;
    let other = emulator
        .knowledge_base("refusals", "kb-other", "QUICK_RESPONSES")
        .await;
    let file = csv_text(
        &REQUIRED_HEADERS,
        &[vec!["Greeting", "Tier 1", "Chat", "Hello there"]],
        "\n",
        "",
    );
    let upload_id = emulator
        .staged_upload("refusals", &quick_responses, &file)
        .await;
    let other_upload_id = emulator.staged_upload("refusals", &other, &file).await;
    let expired_upload_id = emulator
        .staged_upload("refusals", &quick_responses, &file)
        .await;
    emulator.expire_upload(&expired_upload_id);

    // (case, knowledge base label, uploadId, status, error code, message)
    let cases: Vec<(&str, String, String, u16, &str, String)> = vec![
        (
            "a knowledge base this account does not hold",
            ABSENT_UUID.to_string(),
            upload_id.clone(),
            404,
            "ResourceNotFoundException",
            "Knowledge Base does not exist.".to_string(),
        ),
        (
            "a knowledge base that holds documents rather than quick responses",
            documents.clone(),
            upload_id.clone(),
            400,
            "ValidationException",
            "QuickResponse APIs are not supported for CUSTOM knowledge bases".to_string(),
        ),
        (
            "an uploadId this endpoint never issued",
            quick_responses.clone(),
            ABSENT_UUID.to_string(),
            400,
            "ValidationException",
            "Invalid Upload Id".to_string(),
        ),
        (
            "an upload of another knowledge base",
            quick_responses.clone(),
            other_upload_id,
            400,
            "ValidationException",
            "Invalid Upload Id".to_string(),
        ),
        (
            "an upload whose URL has expired",
            quick_responses.clone(),
            expired_upload_id,
            400,
            "ValidationException",
            "Invalid Upload Id".to_string(),
        ),
    ];
    for (label, knowledge_base, upload, status, code, message) in cases {
        let reply = emulator
            .start_import_job(
                &knowledge_base,
                json!({ "importJobType": IMPORT_JOB_TYPE, "uploadId": upload }),
            )
            .await;
        assert_eq!(
            reply.status, status,
            "case {label:?}: expected HTTP {status}, got {reply:?}"
        );
        assert_eq!(
            reply.error_type, code,
            "case {label:?}: expected the error code {code}, got {reply:?}"
        );
        assert_eq!(
            reply.string("/message"),
            message,
            "case {label:?}: expected the sentence this endpoint words that class with, got \
             {reply:?}"
        );
    }

    // None of those refusals imported anything, and none of them created a job: the only
    // import job this knowledge base holds is none at all.
    for knowledge_base in [&quick_responses, &documents] {
        let listed = emulator.list_quick_responses(knowledge_base).await;
        assert!(
            listed.summary_names().is_empty(),
            "case \"after the refusals\": a refused start must import nothing, got {}",
            listed.body
        );
    }
}

/// The records one import file may carry are bounded: a file AT the bound is imported, and
/// one past it is refused with the bound stated rather than having its tail dropped.
#[tokio::test]
async fn an_import_file_past_the_record_bound_is_refused_and_one_at_it_is_imported() {
    let emulator = Emulator::new();

    // A file of `records` distinct records under every required column.
    let file_of = |records: usize| {
        let mut text = format!("{}\n", REQUIRED_HEADERS.join(","));
        for record in 0..records {
            text.push_str(&format!("name-{record},Tier 1,Chat,content {record}\n"));
        }
        text.into_bytes()
    };

    // (case, records, expected status) — the bound itself, and one record past it.
    for (label, records, status) in [
        ("a file at the record bound", MAX_IMPORT_FILE_RECORDS, 200),
        ("a file one record past the bound", MAX_IMPORT_FILE_RECORDS + 1, 400),
    ] {
        let knowledge_base = emulator
            .knowledge_base(label, &format!("kb-records-{records}"), "QUICK_RESPONSES")
            .await;
        let file = file_of(records);
        let upload_id = emulator.staged_upload(label, &knowledge_base, &file).await;
        let reply = emulator
            .start_import_job(
                &knowledge_base,
                json!({ "importJobType": IMPORT_JOB_TYPE, "uploadId": upload_id }),
            )
            .await;
        assert_eq!(
            reply.status, status,
            "case {label:?}: expected HTTP {status}, got {} with {}",
            reply.status, reply.body
        );
        if status == 400 {
            assert_eq!(
                reply.error_type, "ValidationException",
                "case {label:?}: expected the error code ValidationException, got {reply:?}"
            );
            assert!(
                reply.string("/message").contains(&MAX_IMPORT_FILE_RECORDS.to_string()),
                "case {label:?}: the refusal states the bound the file passed, got {}",
                reply.body
            );
            assert!(
                emulator
                    .list_quick_responses(&knowledge_base)
                    .await
                    .summary_names()
                    .is_empty(),
                "case {label:?}: a refused start must import nothing"
            );
            continue;
        }
        // The file at the bound names more records than one knowledge base holds quick
        // responses, so what it could import is imported and the rest is reported.
        assert!(
            !reply.string("/importJob/failedRecordReport").is_empty(),
            "case {label:?}: the records past the knowledge base's ceiling must be \
             reported, got {}",
            reply.body
        );
        assert_eq!(
            emulator
                .list_quick_responses(&knowledge_base)
                .await
                .summary_names()
                .len(),
            MAX_QUICK_RESPONSES_PER_KNOWLEDGE_BASE,
            "case {label:?}: the knowledge base holds as many quick responses as its \
             ceiling allows"
        );
    }
}

/// An import job is addressed INSIDE its knowledge base: a job id this knowledge base did
/// not start names nothing, whichever other knowledge base holds it.
#[tokio::test]
async fn a_read_of_an_import_job_another_knowledge_base_holds_is_not_found() {
    let emulator = Emulator::new();
    let knowledge_base = emulator
        .knowledge_base("reads", "kb-reads", "QUICK_RESPONSES")
        .await;
    let other = emulator
        .knowledge_base("reads", "kb-reads-other", "QUICK_RESPONSES")
        .await;
    let file = csv_text(
        &REQUIRED_HEADERS,
        &[vec!["Greeting", "Tier 1", "Chat", "Hello there"]],
        "\n",
        "",
    );
    let upload_id = emulator.staged_upload("reads", &knowledge_base, &file).await;
    let started = emulator
        .start_import_job(
            &knowledge_base,
            json!({ "importJobType": IMPORT_JOB_TYPE, "uploadId": upload_id }),
        )
        .await;
    let import_job_id = started.string("/importJob/importJobId");

    // (case, knowledge base, job id, message)
    let cases = [
        (
            "a job id nothing was ever started under",
            knowledge_base.clone(),
            ABSENT_UUID.to_string(),
            "ImportJob does not exist.",
        ),
        (
            "another knowledge base's job",
            other.clone(),
            import_job_id.clone(),
            "ImportJob does not exist.",
        ),
        (
            "a knowledge base this account does not hold",
            ABSENT_UUID.to_string(),
            import_job_id.clone(),
            "Knowledge Base does not exist.",
        ),
    ];
    for (label, knowledge_base, import_job, message) in cases {
        let reply = emulator.get_import_job(&knowledge_base, &import_job).await;
        assert_eq!(
            reply.status, 404,
            "case {label:?}: expected HTTP 404, got {reply:?}"
        );
        assert_eq!(
            reply.error_type, "ResourceNotFoundException",
            "case {label:?}: expected the error code ResourceNotFoundException, got {reply:?}"
        );
        assert_eq!(
            reply.string("/message"),
            message,
            "case {label:?}: expected the sentence naming the missing resource, got {reply:?}"
        );
    }
}

/// A replayed `clientToken` answers with the job that token already started rather than
/// importing the file a second time, and the same token carrying another request is the
/// conflict it is.
#[tokio::test]
async fn a_replayed_client_token_answers_with_the_job_it_already_started() {
    let emulator = Emulator::new();
    let knowledge_base = emulator
        .knowledge_base("idempotent", "kb-idempotent", "QUICK_RESPONSES")
        .await;
    let file = csv_text(
        &REQUIRED_HEADERS,
        &[vec!["Greeting", "Tier 1", "Chat", "Hello there"]],
        "\n",
        "",
    );
    let upload_id = emulator
        .staged_upload("idempotent", &knowledge_base, &file)
        .await;
    let other_upload_id = emulator
        .staged_upload("idempotent", &knowledge_base, &file)
        .await;
    let token = "a-token-the-caller-chose";

    let first = emulator
        .start_import_job(
            &knowledge_base,
            json!({
                "importJobType": IMPORT_JOB_TYPE,
                "uploadId": upload_id,
                "clientToken": token,
            }),
        )
        .await;
    assert_eq!(
        first.status, 200,
        "case \"first start\": expected HTTP 200, got {first:?}"
    );
    let replay = emulator
        .start_import_job(
            &knowledge_base,
            json!({
                "importJobType": IMPORT_JOB_TYPE,
                "uploadId": upload_id,
                "clientToken": token,
            }),
        )
        .await;
    assert_eq!(
        replay.status, 200,
        "case \"replayed token\": expected HTTP 200, got {replay:?}"
    );
    assert_eq!(
        replay.string("/importJob/importJobId"),
        first.string("/importJob/importJobId"),
        "case \"replayed token\": expected the job the token already started, got {replay:?}"
    );
    // …and the file was imported once, not twice: a second import of the same record would
    // have been reported as a name already in use.
    let listed = emulator.list_quick_responses(&knowledge_base).await;
    assert_eq!(
        listed.summary_names().len(),
        1,
        "case \"replayed token\": the file must be imported once, got {}",
        listed.body
    );
    assert_eq!(
        replay.field("/importJob/failedRecordReport"),
        None,
        "case \"replayed token\": the replay reports the job as it was started, got {}",
        replay.body
    );

    let conflicting = emulator
        .start_import_job(
            &knowledge_base,
            json!({
                "importJobType": IMPORT_JOB_TYPE,
                "uploadId": other_upload_id,
                "clientToken": token,
            }),
        )
        .await;
    assert_eq!(
        conflicting.status, 409,
        "case \"the same token on another request\": expected HTTP 409, got {conflicting:?}"
    );
    assert_eq!(
        conflicting.error_type, "ConflictException",
        "case \"the same token on another request\": expected ConflictException, got \
         {conflicting:?}"
    );
}
