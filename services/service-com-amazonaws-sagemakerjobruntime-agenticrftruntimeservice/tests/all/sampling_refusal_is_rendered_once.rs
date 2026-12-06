// SPDX-License-Identifier: CC0-1.0

//! WHICH modelled error a sampling call that was not served is reported as is
//! decided in ONE place.
//!
//! RULE: the shared sampling path answers a call it will not serve with a
//! `state::SamplingRefusal` that carries both the decision and the sentence —
//! which class of error the answer belongs to (`SamplingRefusal::is_quota`,
//! `SamplingRefusal::is_internal`) and what to report
//! (`SamplingRefusal::into_message`) — and each sampling operation renders that
//! one refusal through its OWN modelled error constructors
//! (`SamplingRefusal::into_modelled_error`): a quota as its
//! `ServiceQuotaExceededException`, a call this EMULATOR could not serve as its
//! `InternalServiceError`, anything else as its `ValidationException`.
//! So for every class of refusal the wire answer follows from the shared
//! decision alone — the same status, the same error code and the same sentence
//! on `/sample` and on `/sample-with-response-stream` — and neither operation
//! can come to report a class differently from the other.
//!
//! The rows span the classes of refusal the shared path can answer with, which is
//! what the rule generalises over: a request that carries no inference payload, a
//! `JobArn` that resolves to no created job, a trajectory `CompleteRollout`
//! sealed (with either terminal status), a payload larger than one captured turn
//! may retain, the per-trajectory turn bound, and the store-wide trajectory
//! bound — four of them invalid and two of them quotas, so the two arms of the
//! shared decision are both driven. Each row is asked of the shared path
//! directly, and then driven over the wire through BOTH operations.
//!
//! The third class is the emulator's own: a response body it could not render
//! WHOLE. Its suites are at the end of this file — the body builders and the
//! framing they share, the shared path's answer when a body cannot be rendered,
//! and the wire answer that class carries.
//!
//! Every wire answer goes through a [`MultiServiceRouter`], and the store is read
//! afterwards the way the NEXT request would read it.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::state;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState as ServiceState;
use service_com_amazonaws_sagemakerjobruntime_agenticrftruntimeservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The shared harness: the wire-answer reduction and the job-directory setup every suite
// of this crate drives (`tests/all/harness.rs`).
use crate::harness::{
    create_job_at_arn as create_job, job_arn, mounted_service, send, stream_events, Reply,
    JOB_ARN_HEADER, SAMPLE_PATH, SAMPLE_STREAM_PATH, TRAJECTORY_ID_HEADER,
};

/// What a refusal the shared path calls a quota is answered with, and what every
/// other refusal is answered with.
///
/// Source: the errors both sampling operations bind
/// (`smithy_query(query="operation",operation="Sample,SampleWithResponseStream")`
/// — `ServiceQuotaExceededException` at `httpError` 402 and `ValidationException`
/// at `httpError` 400 on each of them).
const QUOTA_ANSWER: (u16, &str) = (402, "ServiceQuotaExceededException");
const INVALID_ANSWER: (u16, &str) = (400, "ValidationException");

/// What a call this EMULATOR could not serve is answered with.
///
/// Source: the same query — `InternalServiceError` at `httpError` 500 on both
/// sampling operations.
const INTERNAL_ANSWER: (u16, &str) = (500, "InternalServiceError");

/// The state a row puts the emulator in before the sampling call under test.
enum Setup {
    /// The job the call names was never created.
    NoJob,
    /// The job exists and the trajectory holds no turn yet.
    JobOnly,
    /// The job exists and the trajectory is sealed with this terminal status.
    Sealed(state::CompletionStatus),
    /// The job exists and the trajectory already holds the per-trajectory turn
    /// bound.
    AtTurnBound,
    /// The job exists and the store already holds the trajectory bound, under
    /// ids other than the one the row addresses.
    AtTrajectoryBound,
}

/// One row: a state, a payload, the class of refusal the shared path owes it, and
/// the sentence it is reported with.
struct Case {
    case: &'static str,
    setup: Setup,
    job_arn: String,
    trajectory_id: &'static str,
    payload: Vec<u8>,
    /// Whether this class of refusal is a quota being reached, rather than a
    /// request that is invalid or conflicts with the trajectory's state.
    quota: bool,
    message: String,
}

/// An OpenAI-compatible chat-completions request body.
fn chat_payload(text: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "messages": [{ "role": "user", "content": text }] }))
        .expect("a serializable payload")
}

/// The sentence a sampling call carrying no inference payload is refused with: the
/// modelled `@required` violation of `Body`, in the standard constraint envelope and with
/// no value shown, because the member is `@httpPayload` — the whole request body is its
/// value, so a request without one carries no member — and `@sensitive`
/// (`smithy_query(query="operation",operation="Sample")`).
const ABSENT_PAYLOAD_MESSAGE: &str =
    "1 validation error detected: Value at 'body' failed to satisfy constraint: \
     Member must not be null";

fn cases() -> Vec<Case> {
    let created = job_arn("aws", "us-east-1", "123456789012", "AgentRFT", "mapped-run");
    let missing = job_arn(
        "aws",
        "us-east-1",
        "210987654321",
        "AgentRFTEvaluation",
        "never-created",
    );
    vec![
        Case {
            case: "a request carrying no inference payload",
            setup: Setup::JobOnly,
            job_arn: created.clone(),
            trajectory_id: "traj-empty",
            payload: Vec::new(),
            quota: false,
            message: ABSENT_PAYLOAD_MESSAGE.to_string(),
        },
        Case {
            case: "a JobArn no create ever minted",
            setup: Setup::NoJob,
            job_arn: missing.clone(),
            trajectory_id: "traj-no-job",
            payload: chat_payload("route me somewhere"),
            quota: false,
            message: state::job_not_found_message(&missing),
        },
        Case {
            case: "a trajectory sealed as ready",
            setup: Setup::Sealed(state::CompletionStatus::Ready),
            job_arn: created.clone(),
            trajectory_id: "traj-sealed-ready",
            payload: chat_payload("one more turn"),
            quota: false,
            message: state::AppendRefusal::Sealed {
                status: state::TrajectoryStatus::Ready,
                completion_status: Some(state::CompletionStatus::Ready),
            }
            .message("traj-sealed-ready"),
        },
        Case {
            case: "a trajectory sealed as failed, addressed with a non-JSON payload",
            setup: Setup::Sealed(state::CompletionStatus::Failed),
            job_arn: created.clone(),
            trajectory_id: "traj-sealed-failed",
            payload: b"not JSON at all".to_vec(),
            quota: false,
            message: state::AppendRefusal::Sealed {
                status: state::TrajectoryStatus::Failed,
                completion_status: Some(state::CompletionStatus::Failed),
            }
            .message("traj-sealed-failed"),
        },
        Case {
            case: "a payload larger than one captured turn may retain",
            setup: Setup::JobOnly,
            job_arn: created.clone(),
            trajectory_id: "traj-too-large",
            payload: vec![b'x'; state::MAX_TURN_BODY_BYTES + 1],
            quota: false,
            message: state::AppendRefusal::BodyTooLarge {
                bytes: state::MAX_TURN_BODY_BYTES + 1,
            }
            .message("traj-too-large"),
        },
        Case {
            case: "a trajectory already holding the turn bound",
            setup: Setup::AtTurnBound,
            job_arn: created.clone(),
            trajectory_id: "traj-full",
            payload: chat_payload("one more turn"),
            quota: true,
            message: state::AppendRefusal::TurnQuota.message("traj-full"),
        },
        Case {
            case: "a store already holding the trajectory bound",
            setup: Setup::AtTrajectoryBound,
            job_arn: created,
            trajectory_id: "traj-one-too-many",
            payload: chat_payload("a rollout that does not fit"),
            quota: true,
            message: state::AppendRefusal::TrajectoryQuota.message("traj-one-too-many"),
        },
    ]
}

/// One tiny captured turn, for seeding a trajectory that has reached a bound.
fn seed_turn(index: usize, now: SystemTime) -> state::Turn {
    state::Turn {
        request_body: b"{}".to_vec(),
        request_content_type: Some(state::JSON_CONTENT_TYPE.to_string()),
        response_body: b"{}".to_vec(),
        response_content_type: Some(state::JSON_CONTENT_TYPE.to_string()),
        streamed: false,
        index,
        at: now,
    }
}

/// Put the emulator in the row's state. Seeded directly into the store rather
/// than driven through a thousand requests, so a row about a bound costs one
/// insert.
fn apply_setup(engine: &engine::InMemoryEngine, case: &Case) {
    if !matches!(case.setup, Setup::NoJob) {
        create_job(engine, &case.job_arn);
    }
    let store = engine.state::<ServiceState>();
    let now = SystemTime::now();
    match case.setup {
        Setup::NoJob | Setup::JobOnly => {}
        Setup::Sealed(completion_status) => {
            let mut trajectory = state::Trajectory::new(&case.job_arn, case.trajectory_id, now);
            trajectory.turns.push(seed_turn(0, now));
            trajectory.status = completion_status.lifecycle_status();
            trajectory.completion_status = Some(completion_status);
            store.lock().trajectories.insert(
                state::trajectory_key(&case.job_arn, case.trajectory_id),
                trajectory,
            );
        }
        Setup::AtTurnBound => {
            let mut trajectory = state::Trajectory::new(&case.job_arn, case.trajectory_id, now);
            trajectory.turns = (0..state::MAX_TURNS_PER_TRAJECTORY)
                .map(|index| seed_turn(index, now))
                .collect();
            store.lock().trajectories.insert(
                state::trajectory_key(&case.job_arn, case.trajectory_id),
                trajectory,
            );
        }
        Setup::AtTrajectoryBound => {
            let mut guard = store.lock();
            for index in 0..state::MAX_TRAJECTORIES {
                let id = format!("seeded-{index}");
                guard.trajectories.insert(
                    state::trajectory_key(&case.job_arn, &id),
                    state::Trajectory::new(&case.job_arn, &id, now),
                );
            }
        }
    }
}

/// How many turns the row's trajectory holds, read the way the next request would
/// read it.
fn captured_turns(engine: &engine::InMemoryEngine, case: &Case) -> usize {
    let store = engine.state::<ServiceState>();
    let guard = store.lock();
    guard
        .trajectory(&case.job_arn, case.trajectory_id)
        .map_or(0, |trajectory| trajectory.turns.len())
}

/// What the SHARED sampling path answers the row's call with, before any
/// operation names an error for it.
fn shared_refusal(case: &Case) -> state::SamplingRefusal {
    let (engine, _router) = mounted_service();
    apply_setup(&engine, case);
    let store = state::service_state(&*engine).expect("the mounted service holds its own store");
    let headers = ::http::HeaderMap::new();
    let answer = state::serve_sampling_turn(
        &*engine,
        &store,
        &crate::harness::addressed_region(&case.job_arn),
        &state::TurnRequest {
            job_arn: &case.job_arn,
            trajectory_id: case.trajectory_id,
            request_body: &case.payload,
            headers: &headers,
            streamed: false,
            at: SystemTime::now(),
        },
        // No row of the table is refused by a rule that measures the response
        // half, so nothing has to be rendered to reach its refusal.
        |_| Ok((Vec::new(), state::JSON_CONTENT_TYPE.to_string())),
    );
    match answer {
        Ok(served) => panic!(
            "case {:?}: expected the shared path to refuse the call, it served {served:?}",
            case.case
        ),
        Err(refusal) => refusal,
    }
}

/// One sampling call on `path`.
async fn sample(
    router: &MultiServiceRouter,
    path: &str,
    job_arn: &str,
    trajectory_id: &str,
    payload: &[u8],
) -> Reply {
    send(
        router,
        path,
        &[
            (JOB_ARN_HEADER, job_arn),
            (TRAJECTORY_ID_HEADER, trajectory_id),
            ("content-type", "application/json"),
        ],
        payload.to_vec(),
    )
    .await
}

/// RULE: the quota-vs-invalid decision is the shared path's, and each sampling
/// operation only names its own modelled error for it — so for every class of
/// refusal the status, the error code and the sentence both operations answer
/// follow from the one `SamplingRefusal`, and a refused call captures nothing.
#[tokio::test]
async fn one_refusal_class_renders_as_each_operations_own_error() {
    for case in cases() {
        let refusal = shared_refusal(&case);
        assert_eq!(
            refusal.is_quota(),
            case.quota,
            "case {:?}: expected the shared path to decide quota = {}, got {}",
            case.case,
            case.quota,
            refusal.is_quota()
        );
        let (expected_status, expected_code) = if refusal.is_quota() {
            QUOTA_ANSWER
        } else {
            INVALID_ANSWER
        };
        let shared_message = refusal.into_message();
        assert_eq!(
            shared_message, case.message,
            "case {:?}: expected the shared sentence {:?}, got {shared_message:?}",
            case.case, case.message
        );

        for path in [SAMPLE_PATH, SAMPLE_STREAM_PATH] {
            let (engine, router) = mounted_service();
            apply_setup(&engine, &case);
            let before = captured_turns(&engine, &case);

            let reply = sample(
                &router,
                path,
                &case.job_arn,
                case.trajectory_id,
                &case.payload,
            )
            .await;

            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (expected_status, expected_code),
                "case {:?} on {path}: expected the shared decision to be rendered as \
                 {expected_status} {expected_code}, got {} {:?} / {}",
                case.case,
                reply.status,
                reply.error_type,
                reply.text()
            );
            assert_eq!(
                reply.message(),
                shared_message,
                "case {:?} on {path}: expected the shared sentence {shared_message:?}, got {:?}",
                case.case,
                reply.message()
            );
            let after = captured_turns(&engine, &case);
            assert_eq!(
                after, before,
                "case {:?} on {path}: expected a refused call to capture nothing, got {after} \
                 turns after {before}",
                case.case
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The third class: a response body this emulator could not render WHOLE
// ---------------------------------------------------------------------------

/// WHICH of a sampling operation's modelled error constructors the shared decision
/// reached, and with which sentence.
///
/// The three closures `SamplingRefusal::into_modelled_error` chooses between, named so
/// a row asserts on the CHOICE rather than on a flag.
#[derive(Debug, PartialEq, Eq)]
enum Rendered {
    Quota(String),
    Invalid(String),
    Internal(String),
}

/// Render one shared refusal exactly as a sampling operation does: by handing the
/// shared decision its own error constructors.
fn rendered(refusal: state::SamplingRefusal) -> Rendered {
    refusal.into_modelled_error(Rendered::Quota, Rendered::Invalid, Rendered::Internal)
}

/// A failure of this emulator's own rendering, worded by the one function that words
/// it, for a row that drives the shared path with a body that cannot be rendered.
fn rendering_failure(part: &str) -> state::ResponseBodyFailure {
    state::ResponseBodyFailure::new(state::unrendered_body_message(
        part,
        "the frame could not be encoded",
    ))
}

/// RULE: a streamed body that renders whole is one `PayloadPart` event per chunk, in
/// order, each announcing the media type its own chunk is in — the delivery a chunk that
/// could not be framed would break, which is why such a chunk is reported
/// ([`a_body_that_cannot_be_rendered_whole_is_reported_and_captures_nothing`]) rather
/// than dropped from the body.
#[test]
fn every_chunk_of_a_streamed_body_is_one_payload_part_frame() {
    let arn = job_arn("aws", "us-east-1", "123456789012", "AgentRFT", "framing-run");
    let documents_of_a_turn = state::stream_chunk_documents(
        &arn,
        "traj-framing",
        0,
        &chat_payload("frame this turn"),
        SystemTime::now(),
    );

    // Rows differ along how many chunks the body carries and what they hold: none, one,
    // several written by hand, and the chunks of a real streamed turn.
    let rows: [(&str, Vec<Value>); 4] = [
        ("no chunks at all", Vec::new()),
        (
            "one chunk that frames",
            vec![json!({"delta": {"content": "a"}})],
        ),
        (
            "three chunks that frame",
            vec![
                json!({"delta": {"role": "assistant", "content": "a"}}),
                json!({"delta": {"content": " b"}}),
                json!({"delta": {}, "finish_reason": "stop"}),
            ],
        ),
        ("the chunks of a real streamed turn", documents_of_a_turn),
    ];

    for (case, documents) in rows {
        let body = state::frame_stream_chunks(&documents).unwrap_or_else(|failure| {
            panic!(
                "case {case:?}: expected {} chunk(s) to frame, got {:?}",
                documents.len(),
                failure.message()
            )
        });
        let events = stream_events(&body).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a body of event-stream frames, got {error}")
        });
        assert_eq!(
            events.len(),
            documents.len(),
            "case {case:?}: expected one frame per chunk ({}), got {}",
            documents.len(),
            events.len()
        );
        for (position, event) in events.iter().enumerate() {
            assert_eq!(
                (
                    event.message_type.as_deref(),
                    event.event_type.as_deref(),
                    event.payload_content_type.as_deref()
                ),
                (
                    Some("event"),
                    Some("PayloadPart"),
                    Some(state::JSON_CONTENT_TYPE)
                ),
                "case {case:?} frame {position}: expected a PayloadPart event carrying a \
                 JSON payload, got {:?} / {:?} / {:?}",
                event.message_type,
                event.event_type,
                event.payload_content_type
            );
            assert_eq!(
                event.document, documents[position],
                "case {case:?} frame {position}: expected the chunk document {:?}, got {:?}",
                documents[position], event.document
            );
        }
    }
}

/// RULE: a body that renders WHOLE is the only body that is served — and a streamed one
/// delivers exactly the text the single document reports, so a client that concatenates
/// the deltas reconstructs it piece for piece.
#[test]
fn a_whole_streamed_body_reconstructs_the_one_documents_text() {
    let arn = job_arn("aws", "us-east-1", "210987654321", "AgentRFT", "whole-run");
    let created = SystemTime::now();

    // Rows differ along the form and the size of the inference payload and the turn's
    // position, which is what the rendered text, the chunk count and the totals vary
    // with.
    let rows: [(&str, usize, Vec<u8>); 5] = [
        ("a payload with no prompt-bearing field", 0, b"{}".to_vec()),
        (
            "a chat-completions payload",
            0,
            chat_payload("hello there model"),
        ),
        ("a payload that is not JSON at all", 1, b"not JSON".to_vec()),
        (
            "a payload carrying many prompt tokens",
            7,
            chat_payload(&"token ".repeat(64)),
        ),
        ("an empty JSON array", 2, b"[]".to_vec()),
    ];

    for (case, index, payload) in rows {
        let trajectory_id = "traj-whole";
        let document = state::sample_response_body(&arn, trajectory_id, index, &payload, created)
            .unwrap_or_else(|failure| {
                panic!(
                    "case {case:?}: expected the completion document to render, got {:?}",
                    failure.message()
                )
            });
        let envelope: Value = serde_json::from_slice(&document).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a JSON completion document, got {error}")
        });
        let expected_text = envelope["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let body =
            state::sample_stream_response_body(&arn, trajectory_id, index, &payload, created)
                .unwrap_or_else(|failure| {
                    panic!(
                        "case {case:?}: expected the streamed body to render, got {:?}",
                        failure.message()
                    )
                });
        let events = stream_events(&body).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a body of event-stream frames, got {error}")
        });
        let reconstructed: String = events
            .iter()
            .filter_map(|event| event.document["choices"][0]["delta"]["content"].as_str())
            .collect();
        assert_eq!(
            reconstructed, expected_text,
            "case {case:?}: expected the deltas to reconstruct {expected_text:?}, got \
             {reconstructed:?}"
        );
        let last = events
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: expected at least one frame"));
        assert_eq!(
            last.document["usage"],
            envelope["usage"],
            "case {case:?}: expected the closing chunk to report the turn's own usage {:?}, got \
             {:?}",
            envelope["usage"],
            last.document["usage"]
        );
    }
}

/// RULE: a response body this emulator could not render whole is reported as the
/// server's own failure — never served — and the turn it was rendered for is not
/// captured, so no trajectory retains an incomplete body either.
#[test]
fn a_body_that_cannot_be_rendered_whole_is_reported_and_captures_nothing() {
    // Rows differ along WHERE in the trajectory the turn would have been captured (its
    // first turn, a later one) and along the form and size of the payload — what the
    // rule generalises over, since the body is rendered for a position and a prompt.
    let rows: [(&str, usize, Vec<u8>); 4] = [
        (
            "the first turn of a trajectory nothing sampled yet",
            0,
            chat_payload("render me"),
        ),
        (
            "a later turn of a trajectory that already holds turns",
            3,
            chat_payload("render me too"),
        ),
        (
            "a payload that is not JSON at all",
            1,
            b"not JSON at all".to_vec(),
        ),
        (
            "a payload carrying many prompt tokens",
            2,
            chat_payload(&"token ".repeat(64)),
        ),
    ];

    for (case, seeded_turns, payload) in rows {
        let arn = job_arn("aws", "us-east-1", "123456789012", "AgentRFT", "render-run");
        let trajectory_id = "traj-render";
        let (engine, _router) = mounted_service();
        create_job(&engine, &arn);
        let store =
            state::service_state(&*engine).expect("the mounted service holds its own store");
        let now = SystemTime::now();
        if seeded_turns > 0 {
            let mut trajectory = state::Trajectory::new(&arn, trajectory_id, now);
            trajectory.turns = (0..seeded_turns)
                .map(|index| seed_turn(index, now))
                .collect();
            store
                .lock()
                .trajectories
                .insert(state::trajectory_key(&arn, trajectory_id), trajectory);
        }
        let retained_before = store.lock().retained_body_bytes();
        let failure = rendering_failure(&format!("chunk 1 of {}", seeded_turns + 1));
        let headers = ::http::HeaderMap::new();

        let answer = state::serve_sampling_turn(
            &*engine,
            &store,
            &crate::harness::addressed_region(&arn),
            &state::TurnRequest {
                job_arn: &arn,
                trajectory_id,
                request_body: &payload,
                headers: &headers,
                streamed: true,
                at: now,
            },
            |_| Err(failure.clone()),
        );

        let refusal = match answer {
            Ok(served) => panic!(
                "case {case:?}: expected the call to be reported as unserved, it served \
                 {served:?}"
            ),
            Err(refusal) => refusal,
        };
        assert!(
            refusal.is_internal() && !refusal.is_quota(),
            "case {case:?}: expected the shared path to call this the emulator's own failure, \
             got internal = {} / quota = {}",
            refusal.is_internal(),
            refusal.is_quota()
        );
        assert_eq!(
            rendered(refusal),
            Rendered::Internal(failure.message().to_string()),
            "case {case:?}: expected the failure to be rendered as the operation's own server \
             error carrying {:?}",
            failure.message()
        );

        let guard = store.lock();
        let captured = guard
            .trajectory(&arn, trajectory_id)
            .map_or(0, |trajectory| trajectory.turns.len());
        assert_eq!(
            captured, seeded_turns,
            "case {case:?}: expected the trajectory to hold the {seeded_turns} turn(s) it held \
             before, got {captured}"
        );
        assert_eq!(
            guard.retained_body_bytes(),
            retained_before,
            "case {case:?}: expected an unrendered body to retain nothing, got {} against \
             {retained_before}",
            guard.retained_body_bytes()
        );
        if seeded_turns == 0 {
            assert!(
                guard.trajectory(&arn, trajectory_id).is_none(),
                "case {case:?}: expected no trajectory to be created for an unrendered body"
            );
        }
    }
}

/// RULE: a call the shared path refuses on ITS OWN terms is refused before any body is
/// rendered, so a rendering that would fail never turns a client refusal into the
/// server's own error.
#[test]
fn a_call_refused_on_its_own_terms_is_refused_before_any_body_is_rendered() {
    for case in cases() {
        let (engine, _router) = mounted_service();
        apply_setup(&engine, &case);
        let store =
            state::service_state(&*engine).expect("the mounted service holds its own store");
        let headers = ::http::HeaderMap::new();

        let answer = state::serve_sampling_turn(
            &*engine,
            &store,
            &crate::harness::addressed_region(&case.job_arn),
            &state::TurnRequest {
                job_arn: &case.job_arn,
                trajectory_id: case.trajectory_id,
                request_body: &case.payload,
                headers: &headers,
                streamed: false,
                at: SystemTime::now(),
            },
            |_| Err(rendering_failure("chunk 1 of 1")),
        );

        let refusal = match answer {
            Ok(served) => panic!(
                "case {:?}: expected the shared path to refuse the call, it served {served:?}",
                case.case
            ),
            Err(refusal) => refusal,
        };
        assert!(
            !refusal.is_internal(),
            "case {:?}: expected a refusal of the CALL, not of the emulator's own rendering",
            case.case
        );
        let expected = if case.quota {
            Rendered::Quota(case.message.clone())
        } else {
            Rendered::Invalid(case.message.clone())
        };
        assert_eq!(
            rendered(refusal),
            expected,
            "case {:?}: expected the call to be rendered as {expected:?}",
            case.case
        );
    }
}

/// RULE, over the wire: the class the shared path reports a failure of this EMULATOR
/// through is answered as the modelled `InternalServiceError` — 500 — by both sampling
/// operations.
///
/// Driven through the condition a request can reach that class with today: a service
/// mounted on an engine that holds no store at all
/// (`state::NO_STATE_STORE_MESSAGE`), reported through the SAME constructor a body that
/// could not be rendered whole is reported through, so what a caller is answered for
/// that class is pinned rather than assumed.
#[tokio::test]
async fn the_emulators_own_failure_is_answered_as_the_modelled_500() {
    let mut router = MultiServiceRouter::new();
    router
        .set_request_authentication(false)
        .register_service(EmulatedService::new(Arc::new(())));
    let arn = job_arn(
        "aws",
        "us-east-1",
        "123456789012",
        "AgentRFT",
        "stateless-run",
    );

    for path in [SAMPLE_PATH, SAMPLE_STREAM_PATH] {
        let reply = sample(
            &router,
            path,
            &arn,
            "traj-stateless",
            &chat_payload("anything at all"),
        )
        .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            INTERNAL_ANSWER,
            "on {path}: expected {} {}, got {} {:?} / {}",
            INTERNAL_ANSWER.0,
            INTERNAL_ANSWER.1,
            reply.status,
            reply.error_type,
            reply.text()
        );
        assert_eq!(
            reply.message(),
            state::NO_STATE_STORE_MESSAGE,
            "on {path}: expected the emulator's own sentence {:?}, got {:?}",
            state::NO_STATE_STORE_MESSAGE,
            reply.message()
        );
    }
}
