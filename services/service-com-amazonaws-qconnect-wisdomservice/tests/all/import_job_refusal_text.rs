// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SENTENCES the import-job plane refuses a request with, driven
//! over the wire through the same router the production emulator mounts.
//!
//! Two rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! * a read of an import job the addressed knowledge base does not hold is refused HTTP 404
//!   `ResourceNotFoundException` with this endpoint's own fixed sentence for the import-job
//!   class — the resource named in prose and the sentence ending without a full stop — which
//!   is NOT the sentence of the knowledge-base class and is not that sentence with the
//!   model's shape name dropped into it. The requested `importJobId` travels in the
//!   exception's own `resourceName` member instead of inside the sentence;
//! * an `uploadId` that is not a live upload of the knowledge base the start addresses is
//!   refused HTTP 400 `ValidationException` with ONE fixed sentence for the whole class,
//!   naming the member exactly as the model spells it — the same sentence whether the
//!   pointer was never issued (however it is spelled, up to the member's published maximum
//!   length), has expired, or was issued under another knowledge base.
//!
//! Both rules are pinned beside the calls they belong to: a job this knowledge base DOES
//! hold reads back through `GetImportJob`, and a live pointer of it starts a job, so the
//! refusals above are answers computed from the store rather than a blanket refusal.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::state;
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for, and the endpoint host it addresses.
const REGION: &str = "eu-central-1";
const ENDPOINT_HOST: &str = "wisdom.eu-central-1.amazonaws.com";

/// The only `KnowledgeBaseType` an import job may be started against — `knowledgeBaseId`'s
/// own documentation states the pairing ("For importing Amazon Q in Connect quick responses,
/// this should be a QUICK_RESPONSES type knowledge base").
const TYPE_QUICK_RESPONSES: &str = "QUICK_RESPONSES";

/// The only `ImportJobType` the model declares
/// (`smithy_query(query="shape",shape="ImportJobType")`).
const IMPORT_JOB_TYPE: &str = "QUICK_RESPONSES";

/// The media type the import file is staged under: the comma-separated file the import flow
/// takes (`smithy_query(query="doc",shape="StartImportJob")`).
const IMPORT_FILE_CONTENT_TYPE: &str = "text/csv";

/// An import file carrying every column a quick-response import reads its resources out of,
/// so a start that gets past the pointer check succeeds.
const IMPORT_FILE: &[u8] = b"Name,Routing Profile(s),Channel,Content\nGreeting,Tier 1,Chat,Hello there\n";

/// The longest `uploadId` the model admits as input
/// (`smithy_query(query="operation",operation="StartImportJob")`: `uploadId` -> `UploadId`,
/// `@length{min:1,max:1200}`), so the table reaches the published bound of the member as well
/// as the short spellings.
const UPLOAD_ID_MAX_LENGTH: usize = 1200;

/// UUID-form ids no mint of this store ever answers with. `importJobId` carries the model's
/// UUID `@pattern`, so a not-found row has to be spelled as a UUID to reach the handler at
/// all.
const ABSENT_UUID: &str = "00000000-0000-0000-0000-000000000000";
const OTHER_ABSENT_UUID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// The fixed sentences this endpoint words the two refusal classes with, written out here
/// rather than imported from the implementation so the assertions pin the wire text.
const MESSAGE_IMPORT_JOB_NOT_FOUND: &str = "Import job does not exist";
const MESSAGE_KNOWLEDGE_BASE_NOT_FOUND: &str = "Knowledge Base does not exist.";
const MESSAGE_INVALID_UPLOAD_ID: &str = "Invalid uploadId";

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    body: Value,
}

impl Reply {
    fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn message(&self) -> String {
        self.string("/message")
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
        // Signatures are not what this suite is about; the router still routes by the SigV4
        // credential scope below.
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

    /// Follow a URL this service handed out exactly as a client does.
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
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let bytes = response.into_body().to_vec();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// A `QUICK_RESPONSES` knowledge base, answering its `knowledgeBaseId`.
    async fn knowledge_base(&self, case: &str, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": TYPE_QUICK_RESPONSES })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the knowledge base must be created, got {reply:?}"
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// Stage the import file the way a client does — `StartContentUpload`, then a `PUT` to
    /// the URL it hands out carrying the headers it published — and answer the `uploadId`.
    async fn staged_upload(&self, case: &str, knowledge_base: &str) -> String {
        let started = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base}/upload"),
                Some(json!({ "contentType": IMPORT_FILE_CONTENT_TYPE })),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: the upload must be started, got {started:?}"
        );
        let upload_id = started.string("/uploadId");
        let url = started.string("/url");
        let headers: BTreeMap<String, String> = started
            .body
            .pointer("/headersToInclude")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .map(|(name, value)| {
                        (name.clone(), value.as_str().unwrap_or_default().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let written = self.follow("PUT", &url, &headers, IMPORT_FILE).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the import file must be written to the upload URL, got {written:?}"
        );
        upload_id
    }

    async fn start_import_job(&self, knowledge_base: &str, upload_id: &str) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/importJobs"),
            Some(json!({ "importJobType": IMPORT_JOB_TYPE, "uploadId": upload_id })),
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

    /// Backdate one upload's expiry, so the "the receipt points at no live upload" branch is
    /// reachable without waiting out the URL's time to live.
    fn expire_upload(&self, upload_id: &str) {
        let store = state::service_state(&*self.engine).expect("the service state");
        let mut store = store.lock();
        store
            .content_upload_mut(upload_id)
            .expect("the upload just started")
            .url_expiry = SystemTime::now() - Duration::from_secs(1);
    }
}

/// RULE: a read of an import job the addressed knowledge base does not hold carries this
/// endpoint's own fixed sentence for the import-job class, which names the resource in prose
/// and ends without a full stop, whatever made the job unreachable — and the knowledge-base
/// class keeps its own, different sentence.
#[tokio::test]
async fn a_read_of_an_import_job_that_is_not_held_carries_the_import_job_sentence() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("reads", "kb-import-refusal").await;
    let other = emulator
        .knowledge_base("reads", "kb-import-refusal-other")
        .await;
    let upload_id = emulator.staged_upload("reads", &knowledge_base).await;
    let started = emulator.start_import_job(&knowledge_base, &upload_id).await;
    assert_eq!(
        started.status, 200,
        "case \"a live pointer of this knowledge base\": the start must succeed, got {started:?}"
    );
    let import_job_id = started.string("/importJob/importJobId");

    // The job this knowledge base DOES hold reads back, so every refusal below is an answer
    // computed from the store.
    let read = emulator
        .get_import_job(&knowledge_base, &import_job_id)
        .await;
    assert_eq!(
        (read.status, read.string("/importJob/importJobId")),
        (200, import_job_id.clone()),
        "case \"the job this knowledge base holds\": expected HTTP 200 reporting \
         {import_job_id:?}, got {read:?}"
    );

    // (case, knowledge base, import job id, the sentence, the error class's own code)
    let rows = [
        (
            "a job id nothing was ever started under",
            knowledge_base.clone(),
            ABSENT_UUID.to_string(),
            MESSAGE_IMPORT_JOB_NOT_FOUND,
        ),
        (
            "another job id nothing was ever started under",
            knowledge_base.clone(),
            OTHER_ABSENT_UUID.to_string(),
            MESSAGE_IMPORT_JOB_NOT_FOUND,
        ),
        (
            "a job another knowledge base holds",
            other.clone(),
            import_job_id.clone(),
            MESSAGE_IMPORT_JOB_NOT_FOUND,
        ),
        (
            "a knowledge base this account does not hold",
            ABSENT_UUID.to_string(),
            import_job_id.clone(),
            MESSAGE_KNOWLEDGE_BASE_NOT_FOUND,
        ),
    ];
    for (case, knowledge_base_label, import_job, message) in rows {
        let refused = emulator
            .get_import_job(&knowledge_base_label, &import_job)
            .await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected HTTP 404, got {refused:?}"
        );
        assert_eq!(
            refused.error_type, "ResourceNotFoundException",
            "case {case:?}: expected the error code ResourceNotFoundException, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            message,
            "case {case:?}: expected the sentence this endpoint words that class with, got {:?}",
            refused.message()
        );
        // The sentence is FIXED text: neither the requested job id nor the knowledge base's
        // label appears in it. The requested name travels in the exception's own member.
        for value in [import_job.as_str(), knowledge_base_label.as_str()] {
            assert!(
                !refused.message().contains(value),
                "case {case:?}: the sentence must not quote {value:?}, got {:?}",
                refused.message()
            );
        }
    }

    // The import-job class is its own sentence, not the knowledge-base one with the model's
    // shape name dropped into it.
    assert_ne!(
        MESSAGE_IMPORT_JOB_NOT_FOUND, MESSAGE_KNOWLEDGE_BASE_NOT_FOUND,
        "case \"the two not-found classes\": each class carries its own recorded sentence"
    );

    // The requested name travels in `resourceName`, which the model provides for naming it
    // (`smithy_query(query="shape",shape="ResourceNotFoundException")`).
    let refused = emulator
        .get_import_job(&knowledge_base, OTHER_ABSENT_UUID)
        .await;
    assert_eq!(
        refused.string("/resourceName"),
        OTHER_ABSENT_UUID,
        "case \"the requested job id\": expected it in resourceName, got {refused:?}"
    );
}

/// One row of the upload-pointer table: how the `uploadId` misses, and the id it is spelled
/// as.
#[derive(Debug)]
struct PointerRow {
    case: &'static str,
    upload_id: String,
}

/// RULE: an `uploadId` that is not a live upload of the knowledge base the start addresses is
/// refused with ONE fixed sentence for the whole class, naming the member as the model spells
/// it, however the pointer misses.
#[tokio::test]
async fn an_upload_pointer_that_is_not_live_is_refused_with_one_sentence() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("pointers", "kb-pointers").await;
    let other = emulator
        .knowledge_base("pointers", "kb-pointers-other")
        .await;

    let foreign_upload = emulator.staged_upload("pointers", &other).await;
    let expired_upload = emulator.staged_upload("pointers", &knowledge_base).await;
    emulator.expire_upload(&expired_upload);

    // The rows differ in HOW the pointer misses and in the FORM of the id, including the
    // published maximum length of the member.
    let rows = [
        PointerRow {
            case: "a pointer no start ever issued, spelled freely",
            upload_id: format!("bogus-upload-{ABSENT_UUID}"),
        },
        PointerRow {
            case: "a pointer no start ever issued, in the form this endpoint mints",
            upload_id: ABSENT_UUID.to_string(),
        },
        PointerRow {
            case: "a pointer no start ever issued, at the member's maximum length",
            upload_id: "u".repeat(UPLOAD_ID_MAX_LENGTH),
        },
        PointerRow {
            case: "a pointer of this knowledge base whose URL has expired",
            upload_id: expired_upload,
        },
        PointerRow {
            case: "a live pointer of another knowledge base",
            upload_id: foreign_upload,
        },
    ];
    for row in &rows {
        let case = row.case;
        let refused = emulator
            .start_import_job(&knowledge_base, &row.upload_id)
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {refused:?}"
        );
        assert_eq!(
            refused.error_type, "ValidationException",
            "case {case:?}: expected the error code ValidationException, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            MESSAGE_INVALID_UPLOAD_ID,
            "case {case:?}: expected this endpoint's one sentence for the class, got {:?}",
            refused.message()
        );
        assert!(
            !refused.message().contains(row.upload_id.as_str()),
            "case {case:?}: the sentence must not quote the uploadId, got {:?}",
            refused.message()
        );
    }

    // A live pointer of the addressed knowledge base is accepted, so the refusals above are
    // the store's own verdict rather than a blanket refusal of every start.
    let live_upload = emulator.staged_upload("pointers", &knowledge_base).await;
    let started = emulator.start_import_job(&knowledge_base, &live_upload).await;
    assert_eq!(
        started.status, 200,
        "case \"a live pointer of the addressed knowledge base\": expected HTTP 200, got \
         {started:?}"
    );
    let import_job_id = started.string("/importJob/importJobId");
    let read = emulator
        .get_import_job(&knowledge_base, &import_job_id)
        .await;
    assert_eq!(
        (read.status, read.string("/importJob/uploadId")),
        (200, live_upload.clone()),
        "case \"the started job\": expected HTTP 200 reporting the pointer it imported from, \
         got {read:?}"
    );
}
