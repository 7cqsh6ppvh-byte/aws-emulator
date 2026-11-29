// SPDX-License-Identifier: CC0-1.0

//! What a knowledge base reports about the ingestion of the content it holds.
//!
//! Every assertion goes over the wire, through the same [`MultiServiceRouter`] the
//! production emulator mounts, against the harness the sibling suite
//! `content_constraint_refusals` owns.
//!
//! The rule under test: a knowledge base reports the status of the ingestion of the content
//! it holds — `ingestionStatus` is "Status of ingestion on data source"
//! (`smithy_query(query="doc",shape="KnowledgeBaseData",member="ingestionStatus")`, a
//! `SyncStatus`) — so it follows from where that content's own ingestion has got to:
//!
//! * a knowledge base holding no content at all has nothing ingested yet
//!   (`CREATE_IN_PROGRESS`), and reports no `lastContentModificationTime` either — the
//!   model's own rule for that member: "If no content exists in a knowledge base, this
//!   value is unset";
//! * while any content it holds is still being ingested the knowledge base is
//!   `SYNCING_IN_PROGRESS`;
//! * once every content it holds is ingested it is `SYNC_SUCCESS`, which is the status a
//!   client polls for before reading what it uploaded back.
//!
//! The rows span the knowledge-base types that take content, the number of contents held,
//! and both ends of the transition the clock owes each content — reached by moving the
//! instant that transition is due at, rather than by waiting out a clock, so nothing here
//! depends on how fast the host runs. The poll that follows a real ingestion to its end
//! waits for the CONDITION under a generous deadline.
//!
//! A read reports this and changes nothing: the same read repeated answers the same status,
//! and the status moves only because the clock did.

use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::state;

use super::content_constraint_refusals::{Emulator, REGION};

/// The `SyncStatus` values a knowledge base of this service reports, written out here
/// rather than imported from the implementation
/// (`smithy_query(query="shape",shape="SyncStatus")` declares these three and
/// `SYNC_FAILED`, which nothing here produces).
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
const SYNCING_IN_PROGRESS: &str = "SYNCING_IN_PROGRESS";
const SYNC_SUCCESS: &str = "SYNC_SUCCESS";

/// How long the poll that follows a real ingestion to its end waits for the condition. Far
/// longer than the span the service owes the transition over, so a loaded host does not
/// decide the outcome.
const INGESTION_TIMEOUT: Duration = Duration::from_secs(60);

/// A knowledge base with no content reports that nothing has been ingested into it yet, and
/// no last content modification — whichever type of knowledge base it is.
#[tokio::test]
async fn a_knowledge_base_holding_no_content_reports_its_ingestion_as_not_started() {
    let emulator = Emulator::new();

    // The two types that HOLD content a caller writes, plus one that holds none at all: the
    // member is reported for every knowledge base this endpoint answers with.
    for kind in ["CUSTOM", "QUICK_RESPONSES", "MESSAGE_TEMPLATES"] {
        let created = emulator
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({
                    "name": format!("kb-empty-{kind}"),
                    "knowledgeBaseType": kind,
                })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {kind:?}: expected HTTP 200, got {} with {}",
            created.status, created.body
        );
        let knowledge_base = created.string("/knowledgeBase/knowledgeBaseId");
        // The create's own answer and a later read agree: both report the same record.
        for (source, reply) in [
            ("the create's answer", created),
            (
                "a later read",
                emulator
                    .send("GET", &format!("/knowledgeBases/{knowledge_base}"), None)
                    .await,
            ),
        ] {
            assert_eq!(
                reply.string("/knowledgeBase/ingestionStatus"),
                CREATE_IN_PROGRESS,
                "case {kind:?} ({source}): expected {CREATE_IN_PROGRESS}, got {}",
                reply.body
            );
            assert_eq!(
                reply.body.pointer("/knowledgeBase/lastContentModificationTime"),
                None,
                "case {kind:?} ({source}): a knowledge base with no content reports no \
                 lastContentModificationTime, got {}",
                reply.body
            );
            assert_eq!(
                reply.body.pointer("/knowledgeBase/ingestionFailureReasons"),
                None,
                "case {kind:?} ({source}): nothing failed, so no failure is reported, got {}",
                reply.body
            );
        }
    }
}

/// While any content a knowledge base holds is still being ingested the knowledge base is
/// syncing; once every content it holds is ingested it has synced — whatever number of
/// contents it holds, and whichever of them is the one still ingesting.
#[tokio::test]
async fn the_ingestion_status_follows_the_content_the_knowledge_base_holds() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-syncing", "CUSTOM").await;

    // The rows differ along how many contents the knowledge base holds and which of them is
    // the one whose ingestion is still outstanding: the first, the last, and none.
    let mut contents: Vec<String> = Vec::new();
    for held in 1..=3_usize {
        contents.push(
            emulator
                .content(
                    &knowledge_base,
                    &format!("content-{held}"),
                    format!("passage {held}").as_bytes(),
                )
                .await,
        );
        // Every content ingested: the knowledge base has synced.
        ingestion_due(
            &emulator,
            &knowledge_base,
            &contents,
            SystemTime::now() - Duration::from_secs(1),
        );
        assert_eq!(
            status_of(&emulator, &knowledge_base).await,
            SYNC_SUCCESS,
            "case \"{held} content(s), all ingested\": expected {SYNC_SUCCESS}"
        );

        for outstanding in 0..contents.len() {
            // One content's ingestion still owed, the rest finished.
            ingestion_due(
                &emulator,
                &knowledge_base,
                &contents,
                SystemTime::now() - Duration::from_secs(1),
            );
            ingestion_due(
                &emulator,
                &knowledge_base,
                &contents[outstanding..=outstanding],
                SystemTime::now() + Duration::from_secs(3600),
            );
            assert_eq!(
                status_of(&emulator, &knowledge_base).await,
                SYNCING_IN_PROGRESS,
                "case \"{held} content(s), number {outstanding} still ingesting\": expected \
                 {SYNCING_IN_PROGRESS}"
            );
            // A read reports the status; it does not move it, so the same read repeated
            // answers the same thing.
            assert_eq!(
                status_of(&emulator, &knowledge_base).await,
                SYNCING_IN_PROGRESS,
                "case \"{held} content(s), number {outstanding} still ingesting\": a second \
                 read must answer the same status"
            );
        }
    }
}

/// A knowledge base whose content was just created settles on `SYNC_SUCCESS` by itself: the
/// ingestion is a transition the clock owes, so a client that polls the member reaches the
/// terminal status without anything else being called — and the read then reports when that
/// content was last written.
#[tokio::test]
async fn a_polled_knowledge_base_settles_on_a_successful_sync() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-settles", "CUSTOM").await;
    let content = emulator
        .content(&knowledge_base, "content-settles", b"a passage")
        .await;
    let created = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            None,
        )
        .await;
    let written_at = created
        .body
        .pointer("/content/lastModifiedTime")
        .cloned()
        .unwrap_or(Value::Null);

    let deadline = Instant::now() + INGESTION_TIMEOUT;
    loop {
        let reply = emulator
            .send("GET", &format!("/knowledgeBases/{knowledge_base}"), None)
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"poll the knowledge base\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let status = reply.string("/knowledgeBase/ingestionStatus");
        if status == SYNC_SUCCESS {
            assert_eq!(
                reply.body.pointer("/knowledgeBase/lastContentModificationTime"),
                Some(&written_at),
                "case \"poll the knowledge base\": expected the instant its content was last \
                 written, got {}",
                reply.body
            );
            break;
        }
        assert_eq!(
            status, SYNCING_IN_PROGRESS,
            "case \"poll the knowledge base\": expected one of the two ingestion statuses, got \
             {status:?}"
        );
        assert!(
            Instant::now() < deadline,
            "case \"poll the knowledge base\": the ingestion never settled on {SYNC_SUCCESS}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // The ARN's region is the one the request was signed for, so the row above is a read of
    // this account's own record rather than of some default.
    let read = emulator
        .send("GET", &format!("/knowledgeBases/{knowledge_base}"), None)
        .await;
    assert!(
        read.string("/knowledgeBase/knowledgeBaseArn").contains(REGION),
        "case \"poll the knowledge base\": expected the ARN of the signed region, got {}",
        read.body
    );
}

/// The `ingestionStatus` one `GetKnowledgeBase` reports.
async fn status_of(emulator: &Emulator, knowledge_base_id: &str) -> String {
    let reply = emulator
        .send("GET", &format!("/knowledgeBases/{knowledge_base_id}"), None)
        .await;
    assert_eq!(
        reply.status, 200,
        "case \"read {knowledge_base_id}\": expected HTTP 200, got {} with {}",
        reply.status, reply.body
    );
    reply.string("/knowledgeBase/ingestionStatus")
}

/// Move the instant each of `contents`' ingestion is due to finish at to `at`.
///
/// The transition is one the CLOCK owes, so the two ends of it are reached by moving the
/// instant it is due at rather than by waiting: nothing here sleeps, and the outcome does
/// not depend on how fast the host runs. There is no operation that publishes an ingestion,
/// so this is the state seam.
fn ingestion_due(emulator: &Emulator, knowledge_base_id: &str, contents: &[String], at: SystemTime) {
    let store = state::service_state(&**emulator.engine()).expect("the service state");
    let mut store = store.lock();
    for content_id in contents {
        let content = store
            .content_mut(knowledge_base_id, content_id)
            .expect("a content this suite created");
        content.active_at = at;
    }
}
