// SPDX-License-Identifier: CC0-1.0

//! `ListRetrievalInstructions`, end to end over HTTP: the account's retrieval instructions
//! as summaries without their content.
//!
//! The rules these suites pin:
//!
//! * the listing reports every instruction the account holds, each summary read off the
//!   same stored record `GetRetrievalInstruction` reports, and without the content a
//!   summary is documented not to carry;
//! * `status` returns only the instructions stored in that availability status, so an
//!   instruction crosses from one narrowing to the other when its content review comes due;
//! * `maxResults` shortens the page and `nextToken` resumes it, reporting every instruction
//!   exactly once in one order, whatever the page size;
//! * a `nextToken` this listing never handed out names no position in it;
//! * an instruction a delete removed is no longer listed.
//!
//! Every assertion goes through the router, so each exercises the real wire path (route
//! matching, model constraint validation, serialization) rather than calling a handler.
//!
//! The one thing these tests reach into the store for is the instant a content review comes
//! due: the handlers store that instant rather than sleeping, so a test moves it into the
//! past instead of waiting the span out.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::state::service_state;
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key this
/// service claims on, and the source of the region its ARNs carry.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The values the modelled `RetrievalInstructionStatus` enum admits
/// (`smithy_query(query="shape",shape="RetrievalInstructionStatus")`): which of them an
/// instruction is stored in is what the listing's `status` narrows on.
const INACTIVE: &str = "INACTIVE";
const ACTIVE: &str = "ACTIVE";

/// The members the modelled `RetrievalInstructionSummary` declares
/// (`smithy_query(query="shape",shape="RetrievalInstructionSummary")`), the required ones
/// first: a summary carries these and not the instruction CONTENT.
const REQUIRED_SUMMARY_MEMBERS: [&str; 7] = [
    "retrievalInstructionId",
    "retrievalInstructionArn",
    "name",
    "status",
    "lastTransitionStatus",
    "createdAt",
    "updatedAt",
];

/// One value as a percent-encoded URI component.
fn label(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
}

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Answer {
    fn string(&self, key: &str) -> String {
        self.body[key]
            .as_str()
            .unwrap_or_else(|| panic!("{key:?} is not a string in {:?}", self.body))
            .to_string()
    }

    /// The summaries one page reports, in the order it reports them.
    fn summaries(&self, case: &str) -> Vec<Value> {
        self.body["retrievalInstructionSummaries"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected a summary list, got {:?}", self.body))
            .clone()
    }

    /// The instruction ids one page reports, in the order it reports them.
    fn listed_ids(&self, case: &str) -> Vec<String> {
        self.summaries(case)
            .iter()
            .map(|summary| {
                summary["retrievalInstructionId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case}: an id is a string"))
                    .to_string()
            })
            .collect()
    }

    /// The `nextToken` a page handed out, and `None` on the last one.
    fn next_token(&self) -> Option<String> {
        self.body["nextToken"].as_str().map(ToString::to_string)
    }
}

/// The emulator under test: one router over one shared engine, exactly as the production
/// router mounts this service.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> Answer {
        let bytes = body
            .map(|value| Bytes::from(serde_json::to_vec(&value).expect("serialize request body")))
            .unwrap_or_default();
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "bedrock-agent.eu-west-1.amazonaws.com")
            .header("authorization", AUTHORIZATION)
            .header("content-type", "application/json")
            .body(bytes)
            .expect("build the request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header_error = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let raw = response.into_body();
        let body: Value = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or_else(|error| {
                panic!(
                    "{method} {uri} -> {status} body is not JSON ({error}): {}",
                    String::from_utf8_lossy(&raw)
                )
            })
        };
        let error_type = header_error.or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        });
        Answer {
            status,
            error_type,
            body,
        }
    }

    /// A create that must be accepted, answering the `retrievalInstructionId` it minted.
    async fn create(&self, case: &str, name: &str) -> String {
        let created = self
            .call(
                "POST",
                "/retrievalinstructions/",
                Some(json!({
                    "name": name,
                    "description": format!("the {name} instruction"),
                    "instruction": { "persona": "a careful archivist" },
                })),
            )
            .await;
        assert_eq!(
            created.status, 202,
            "case {case}: expected CreateRetrievalInstruction -> 202, got {created:?}"
        );
        created.string("retrievalInstructionId")
    }

    async fn get(&self, id: &str) -> Answer {
        self.call("GET", &format!("/retrievalinstructions/{}", label(id)), None)
            .await
    }

    async fn delete(&self, id: &str) -> Answer {
        self.call(
            "DELETE",
            &format!("/retrievalinstructions/{}", label(id)),
            None,
        )
        .await
    }

    async fn list(&self, query: &str) -> Answer {
        self.call("GET", &format!("/retrievalinstructions/{query}"), None)
            .await
    }

    /// Bring the content review a create put in flight forward to an instant that has
    /// passed: the handlers store that instant rather than sleeping, so this is what a test
    /// does instead of waiting the span out.
    fn settle_review(&self, case: &str, id: &str) {
        let state = service_state(&*self.engine).expect("the bedrock-agent store");
        let mut state = state.lock();
        let review = state
            .retrieval_instructions
            .get_mut(id)
            .unwrap_or_else(|| panic!("case {case}: expected the stored retrieval instruction"))
            .pending_review
            .as_mut()
            .unwrap_or_else(|| panic!("case {case}: expected a content review in flight"));
        review.due = SystemTime::now() - Duration::from_secs(1);
    }
}

#[tokio::test]
async fn the_listing_reports_every_instruction_as_the_store_holds_it() {
    let emulator = Emulator::new();

    // An account holding none lists none: an empty listing, not a missing resource.
    let empty = emulator.list("").await;
    assert_eq!(
        (empty.status, empty.listed_ids("empty").len(), empty.next_token()),
        (200, 0, None),
        "case empty: expected an empty listing before any create, got {empty:?}"
    );

    let mut created: BTreeSet<String> = BTreeSet::new();
    for name in ["ri-alpha", "ri_beta", "riGamma", "0123456789"] {
        created.insert(emulator.create(name, name).await);
    }

    let all = emulator.list("").await;
    assert_eq!(
        all.status, 200,
        "case all: expected ListRetrievalInstructions -> 200, got {all:?}"
    );
    assert_eq!(
        all.listed_ids("all").into_iter().collect::<BTreeSet<_>>(),
        created,
        "case all: expected every created instruction to be listed, got {all:?}"
    );
    assert_eq!(
        all.next_token(),
        None,
        "case all: expected no nextToken when one page holds everything, got {all:?}"
    );

    // Each summary carries the members the model declares required, and NOT the content a
    // summary is documented to be without; every one of them agrees with the full read of
    // the same instruction.
    for summary in all.summaries("all") {
        let id = summary["retrievalInstructionId"]
            .as_str()
            .expect("a listed id")
            .to_string();
        for member in REQUIRED_SUMMARY_MEMBERS {
            assert!(
                !summary[member].is_null(),
                "case {id}: expected the summary to carry {member}, got {summary:?}"
            );
        }
        assert!(
            summary["instruction"].is_null(),
            "case {id}: expected a summary without the instruction content, got {summary:?}"
        );
        let read = emulator.get(&id).await;
        for member in REQUIRED_SUMMARY_MEMBERS {
            assert_eq!(
                summary[member],
                read.body[member],
                "case {id}: expected the summary's {member} to be the stored one the read \
                 reports, got {summary:?} and {read:?}"
            );
        }
        assert_eq!(
            summary["description"], read.body["description"],
            "case {id}: expected the summary's description to be the stored one, got \
             {summary:?} and {read:?}"
        );
    }
}

#[tokio::test]
async fn the_status_narrowing_follows_the_stored_status() {
    let emulator = Emulator::new();

    // Two instructions, one whose create review has come due and one whose has not: the
    // first is stored ACTIVE, the second INACTIVE, which is the whole of the narrowing.
    let settled = emulator.create("settled", "ri-settled").await;
    let in_review = emulator.create("in-review", "ri-in-review").await;
    emulator.settle_review("settled", &settled);

    let rows = [
        ("ACTIVE", ACTIVE, vec![settled.clone()]),
        ("INACTIVE", INACTIVE, vec![in_review.clone()]),
    ];
    for (case, status, expected) in rows {
        let narrowed = emulator.list(&format!("?status={status}")).await;
        assert_eq!(
            (narrowed.status, narrowed.listed_ids(case)),
            (200, expected.clone()),
            "case {case}: expected only the instructions stored {status}, got {narrowed:?}"
        );
        for summary in narrowed.summaries(case) {
            assert_eq!(
                summary["status"].as_str(),
                Some(status),
                "case {case}: expected every reported summary to carry {status}, got \
                 {summary:?}"
            );
        }
    }

    // An instruction crosses the narrowing when its review comes due, and nothing else
    // moves: the unnarrowed listing reports both the whole time.
    emulator.settle_review("in-review", &in_review);
    let active = emulator.list(&format!("?status={ACTIVE}")).await;
    assert_eq!(
        active.listed_ids("crossed").into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from([settled.clone(), in_review.clone()]),
        "case crossed: expected the settled review to move the instruction into ACTIVE, got \
         {active:?}"
    );
    let inactive = emulator.list(&format!("?status={INACTIVE}")).await;
    assert_eq!(
        inactive.listed_ids("crossed").len(),
        0,
        "case crossed: expected nothing left in INACTIVE, got {inactive:?}"
    );
}

#[tokio::test]
async fn the_listing_pages_over_every_instruction_exactly_once() {
    let emulator = Emulator::new();

    for index in 0..6 {
        emulator.create("paging", &format!("ri-paged-{index}")).await;
    }
    let all = emulator.list("").await;
    let order = all.listed_ids("paging");
    assert_eq!(
        order.len(),
        6,
        "case paging: expected one page to hold every instruction, got {all:?}"
    );

    // The rows are page sizes: one that splits the listing into as many pages as there are
    // instructions, ones that divide it evenly and unevenly, and one past its length.
    for page_size in [1usize, 2, 4, 6, 9] {
        let case = format!("paging/{page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let query = match &token {
                None => format!("?maxResults={page_size}"),
                Some(token) => format!("?maxResults={page_size}&nextToken={token}"),
            };
            let page = emulator.list(&query).await;
            assert_eq!(
                page.status, 200,
                "case {case}: expected a page -> 200, got {page:?}"
            );
            let ids = page.listed_ids(&case);
            assert!(
                !ids.is_empty() && ids.len() <= page_size,
                "case {case}: expected at most {page_size} and at least one per page, got \
                 {page:?}"
            );
            walked.extend(ids);
            pages += 1;
            assert!(
                pages <= 7,
                "case {case}: expected the walk to end, got {pages} pages"
            );
            match page.next_token() {
                None => break,
                Some(next) => token = Some(next),
            }
        }
        assert_eq!(
            walked, order,
            "case {case}: expected paging to report every instruction once, in the listing's \
             order"
        );
    }

    // A token this listing never handed out names no position in it.
    let unissued = emulator.list("?nextToken=not-a-token").await;
    assert_eq!(
        (unissued.status, unissued.error_type.as_deref()),
        (400, Some("ValidationException")),
        "case paging: expected an unissued nextToken -> 400 ValidationException, got \
         {unissued:?}"
    );
}

#[tokio::test]
async fn a_deleted_instruction_leaves_the_listing() {
    let emulator = Emulator::new();

    let first = emulator.create("delete", "ri-listed-1").await;
    let second = emulator.create("delete", "ri-listed-2").await;
    emulator.settle_review("delete", &first);

    let deleted = emulator.delete(&first).await;
    assert_eq!(
        deleted.status, 200,
        "case delete: expected DeleteRetrievalInstruction -> 200, got {deleted:?}"
    );

    let listed = emulator.list("").await;
    assert_eq!(
        (listed.status, listed.listed_ids("delete")),
        (200, vec![second.clone()]),
        "case delete: expected the removed instruction to leave the listing, got {listed:?}"
    );
}
