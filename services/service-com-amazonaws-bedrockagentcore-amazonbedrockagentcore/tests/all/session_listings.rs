// SPDX-License-Identifier: CC0-1.0

//! The two session LISTINGS, end to end over HTTP: `ListBrowserSessions`
//! (`POST /browsers/{browserIdentifier}/sessions/list`) and `ListCodeInterpreterSessions`
//! (`POST /code-interpreters/{codeInterpreterIdentifier}/sessions/list`).
//!
//! The rules under test:
//!
//! 1. a listing reports the sessions the matching start really persisted on the resource it
//!    names, newest first, each summary carrying the same identity, status and instants the
//!    `Get` of that session reports — so the two reads cannot disagree;
//! 2. it pages: a request that names no `maxResults` is served the documented default page
//!    size, a `nextToken` resumes exactly after the page it came with, and walking the pages
//!    yields every session once;
//! 3. `status` selects: a listing asked for one status reports only the sessions at that
//!    status as of now, and one asked for none reports them all;
//! 4. a resource this emulator does not hold has no listing (404 `ResourceNotFoundException`),
//!    and a `nextToken` this operation did not issue is refused 400 `ValidationException`;
//! 5. a listing WRITES nothing: the sessions and their statuses are the same after it.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, over one engine carrying the AgentCore data plane and the control plane that owns
//! the browsers and code interpreters the sessions run on.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as agentcorecontrol;

use super::code_interpreter_tools::SYSTEM_INTERPRETER;
use super::harness::{age_browser_session, label};

/// The browser the service itself provides, held by every account without anything creating
/// it (source: smithy_query query="shape" shape="BrowserId" on the control plane's model).
const SYSTEM_BROWSER: &str = "aws.browser.v1";

/// A `browserId`-shaped identifier nothing created, which therefore names no browser.
const MISSING_BROWSER: &str = "demo_missing_browser-0a1b2c3d4e";

/// Likewise for a code interpreter.
const MISSING_INTERPRETER: &str = "demo_missing_interpreter-0a1b2c3d4e";

/// The page size a listing serves a request that names no `maxResults`: "The default value
/// is 10" (source: smithy_query query="operation"
/// operation="ListBrowserSessions,ListCodeInterpreterSessions", `maxResults`).
const DEFAULT_PAGE: usize = 10;

/// The emulator: the AgentCore data plane and the control plane that owns the resources the
/// sessions run on, over ONE engine.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(agentcorecontrol::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One `restJson1` call to the AgentCore signing name.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |held| {
        bytes::Bytes::from(held.to_string())
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com{path}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/\
             aws4_request, SignedHeaders=host, Signature=0",
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Which session plane a case drives: the two differ in the resource a session runs on, the
/// path it is addressed at and the member that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plane {
    Browser,
    CodeInterpreter,
}

impl Plane {
    /// The resource every session of this case runs on.
    fn resource(self) -> &'static str {
        match self {
            Plane::Browser => SYSTEM_BROWSER,
            Plane::CodeInterpreter => SYSTEM_INTERPRETER,
        }
    }

    /// The path prefix the plane's sessions are addressed under.
    fn prefix(self) -> &'static str {
        match self {
            Plane::Browser => "browsers",
            Plane::CodeInterpreter => "code-interpreters",
        }
    }

    /// The output member naming the resource a session runs on.
    fn identifier_member(self) -> &'static str {
        match self {
            Plane::Browser => "browserIdentifier",
            Plane::CodeInterpreter => "codeInterpreterIdentifier",
        }
    }
}

/// Start one session on `plane`'s resource and answer the `sessionId` it minted.
async fn start_session(router: &MultiServiceRouter, plane: Plane, name: &str) -> String {
    let (status, started) = call(
        router,
        "PUT",
        &format!(
            "/{}/{}/sessions/start",
            plane.prefix(),
            label(plane.resource())
        ),
        Some(json!({"name": name, "sessionTimeoutSeconds": 3_600})),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup start({plane:?}, {name:?}) expected 200, got {status} with {started}"
    );
    started["sessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup start({plane:?}, {name:?}) must mint a sessionId"))
        .to_string()
}

/// Stop one session, as the plane's own stop operation does.
async fn stop_session(router: &MultiServiceRouter, plane: Plane, session_id: &str) {
    let (status, stopped) = call(
        router,
        "PUT",
        &format!(
            "/{}/{}/sessions/stop?sessionId={session_id}",
            plane.prefix(),
            label(plane.resource())
        ),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup stop({plane:?}, {session_id}) expected 200, got {status} with {stopped}"
    );
}

/// One listing call on `resource`, with whatever `body` asks for.
async fn list_sessions(
    router: &MultiServiceRouter,
    plane: Plane,
    resource: &str,
    body: Value,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/{}/{}/sessions/list", plane.prefix(), label(resource)),
        Some(body),
    )
    .await
}

/// The `sessionId` of every item of a listing answer, in the order it reported them.
fn listed_ids(answer: &Value) -> Vec<String> {
    answer["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item["sessionId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The modelled error code an answer carries, with the shape namespace stripped.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// RULES 1 and 5: a listing reports the sessions really started on its resource, newest
/// first, with the same identity, status and instants the `Get` of each one reports — and
/// writes nothing, so a second listing says the same.
#[tokio::test]
async fn a_listing_reports_what_the_starts_persisted() {
    for plane in [Plane::Browser, Plane::CodeInterpreter] {
        let (router, _engine) = emulator();
        // Started oldest first, so "newest first" is the REVERSE of this order.
        let mut started = Vec::new();
        for ordinal in 0..3 {
            let name = format!("listed_session_{ordinal}");
            started.push((name.clone(), start_session(&router, plane, &name).await));
        }

        let (status, answer) =
            list_sessions(&router, plane, plane.resource(), json!({})).await;
        assert_eq!(
            status, 200,
            "case {plane:?}: expected the listing to be served, got {status} with {answer}"
        );
        let newest_first: Vec<String> = started
            .iter()
            .rev()
            .map(|(_, session_id)| session_id.clone())
            .collect();
        assert_eq!(
            listed_ids(&answer),
            newest_first,
            "case {plane:?}: expected the sessions newest first, got {answer}"
        );
        assert!(
            answer.get("nextToken").is_none(),
            "case {plane:?}: a listing that reported everything issues no token, got {answer}"
        );

        // Each summary is the same reading as the session's own `Get`.
        for (position, (name, session_id)) in started.iter().rev().enumerate() {
            let item = &answer["items"][position];
            let case = format!("{plane:?} session {name}");
            assert_eq!(
                item[plane.identifier_member()].as_str(),
                Some(plane.resource()),
                "case {case:?}: expected the resource the session runs on, got {item}"
            );
            assert_eq!(
                item["name"].as_str(),
                Some(name.as_str()),
                "case {case:?}: expected the name the start asked for, got {item}"
            );
            assert_eq!(
                item["status"].as_str(),
                Some("READY"),
                "case {case:?}: a session inside its time-to-live is READY, got {item}"
            );
            let (read_status, read) = call(
                &router,
                "GET",
                &format!(
                    "/{}/{}/sessions/get?sessionId={session_id}",
                    plane.prefix(),
                    label(plane.resource())
                ),
                None,
            )
            .await;
            assert_eq!(
                read_status, 200,
                "case {case:?}: expected the read to be served, got {read_status} with {read}"
            );
            for member in ["status", "createdAt", "name"] {
                assert_eq!(
                    item[member], read[member],
                    "case {case:?}: expected the listing and the read to agree on {member:?}, \
                     got {item} and {read}"
                );
            }
        }

        // RULE 5: reporting changed nothing.
        let (_again_status, again) =
            list_sessions(&router, plane, plane.resource(), json!({})).await;
        assert_eq!(
            listed_ids(&again),
            newest_first,
            "case {plane:?}: a listing must not change what a later listing sees, got {again}"
        );
    }
}

/// RULE 2: the pages. The rows differ along the page size asked for, including none at all
/// (the documented default) and one bigger than the list.
#[tokio::test]
async fn a_listing_pages_through_the_sessions_it_holds() {
    // One more session than the default page carries, so the default's own boundary shows.
    let held = DEFAULT_PAGE + 2;
    for plane in [Plane::Browser, Plane::CodeInterpreter] {
        let (router, _engine) = emulator();
        let mut started = Vec::new();
        for ordinal in 0..held {
            started.push(start_session(&router, plane, &format!("paged_{ordinal}")).await);
        }
        let newest_first: Vec<String> = started.iter().rev().cloned().collect();

        // (case, the maxResults a request asks for, the size of its first page)
        let rows: Vec<(&str, Option<usize>, usize)> = vec![
            ("no maxResults, so the documented default", None, DEFAULT_PAGE),
            ("one session per page", Some(1), 1),
            ("five per page", Some(5), 5),
            ("exactly the number held", Some(held), held),
            ("more than the number held", Some(held + 7), held),
        ];

        for (case, max_results, first_page) in rows {
            let case = format!("{plane:?}: {case}");
            let mut walked: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0;
            loop {
                let mut body = serde_json::Map::new();
                if let Some(max) = max_results {
                    body.insert("maxResults".to_string(), json!(max));
                }
                if let Some(held_token) = token.clone() {
                    body.insert("nextToken".to_string(), json!(held_token));
                }
                let (status, answer) =
                    list_sessions(&router, plane, plane.resource(), Value::Object(body)).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected page {pages} to be served, got {status} with \
                     {answer}"
                );
                let page = listed_ids(&answer);
                if pages == 0 {
                    assert_eq!(
                        page.len(),
                        first_page,
                        "case {case:?}: expected a first page of {first_page}, got {answer}"
                    );
                }
                walked.extend(page);
                pages += 1;
                token = answer
                    .get("nextToken")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if token.is_none() {
                    break;
                }
                assert!(
                    pages <= held + 1,
                    "case {case:?}: the walk must end, got {pages} pages for {held} sessions"
                );
            }
            assert_eq!(
                walked, newest_first,
                "case {case:?}: expected the walk to report every session once, newest first"
            );
        }

        // A token this operation never issued is no resumption point.
        let (status, refused) = list_sessions(
            &router,
            plane,
            plane.resource(),
            json!({"nextToken": "not-a-token-this-operation-issued"}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {plane:?}: expected a forged token to be refused, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {plane:?}: expected the modelled input failure, got {refused}"
        );
    }
}

/// RULE 3: `status` selects. A session is TERMINATED either because a stop terminated it or
/// because its time-to-live has run out, and both readings are what the filter selects on.
#[tokio::test]
async fn a_listing_selects_the_status_it_was_asked_for() {
    for plane in [Plane::Browser, Plane::CodeInterpreter] {
        let (router, engine) = emulator();
        let live = start_session(&router, plane, "still_running").await;
        let stopped = start_session(&router, plane, "stopped_by_a_call").await;
        stop_session(&router, plane, &stopped).await;

        // The browser plane also reaches TERMINATED through the clock alone, with no call:
        // the harness ages the stored session past its own time-to-live.
        let expired = if plane == Plane::Browser {
            let expired = start_session(&router, plane, "past_its_time_to_live").await;
            age_browser_session(
                &engine,
                plane.resource(),
                &expired,
                Duration::from_secs(7_200),
            );
            Some(expired)
        } else {
            None
        };

        // Newest first is the reverse of the order they were started in: the aged one (when
        // this plane has one), then the stopped one, then the one still running.
        let mut terminated: Vec<String> = Vec::new();
        if let Some(expired) = expired.clone() {
            terminated.push(expired);
        }
        terminated.push(stopped.clone());
        let mut everything: Vec<String> = terminated.clone();
        everything.push(live.clone());

        // (case, the status asked for, the sessions that must be reported, newest first)
        let rows: Vec<(&str, Option<&str>, Vec<String>)> = vec![
            ("no status, so every session", None, everything),
            ("only the ones still running", Some("READY"), vec![live.clone()]),
            ("only the terminated ones", Some("TERMINATED"), terminated),
        ];

        for (case, wanted, expected) in rows {
            let case = format!("{plane:?}: {case}");
            let body = match wanted {
                None => json!({}),
                Some(status) => json!({"status": status}),
            };
            let (status, answer) = list_sessions(&router, plane, plane.resource(), body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the listing to be served, got {status} with {answer}"
            );
            assert_eq!(
                listed_ids(&answer),
                expected,
                "case {case:?}: expected {expected:?}, got {answer}"
            );
            if let (Some(wanted), Some(items)) = (wanted, answer["items"].as_array()) {
                for item in items {
                    assert_eq!(
                        item["status"].as_str(),
                        Some(wanted),
                        "case {case:?}: every item must carry the status asked for, got {item}"
                    );
                }
            }
        }
    }
}

/// RULE 4: a resource this emulator does not hold has no listing — the refusal names the
/// resource that did not resolve, exactly as the start and the read of the same plane word
/// it.
#[tokio::test]
async fn a_listing_of_a_resource_nothing_holds_is_refused() {
    let (router, _engine) = emulator();

    // (case, the plane, the identifier nothing holds)
    for (case, plane, missing) in [
        ("a browser nothing created", Plane::Browser, MISSING_BROWSER),
        (
            "a code interpreter nothing created",
            Plane::CodeInterpreter,
            MISSING_INTERPRETER,
        ),
    ] {
        let (status, refused) = list_sessions(&router, plane, missing, json!({})).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ResourceNotFoundException",
            "case {case:?}: expected the modelled lookup failure, got {refused}"
        );
        let said = refused["message"].as_str().unwrap_or_default();
        assert!(
            said.contains(missing),
            "case {case:?}: expected the refusal to name {missing:?}, got {said:?}"
        );
        assert!(
            refused.get("items").is_none(),
            "case {case:?}: a refused listing reports no items, got {refused}"
        );
    }

    // A resource this emulator DOES hold, with no session started on it, has an EMPTY
    // listing rather than a refusal.
    for plane in [Plane::Browser, Plane::CodeInterpreter] {
        let (status, answer) = list_sessions(&router, plane, plane.resource(), json!({})).await;
        assert_eq!(
            status, 200,
            "case {plane:?}: expected the listing to be served, got {status} with {answer}"
        );
        assert_eq!(
            listed_ids(&answer),
            Vec::<String>::new(),
            "case {plane:?}: expected no sessions, got {answer}"
        );
    }
}
