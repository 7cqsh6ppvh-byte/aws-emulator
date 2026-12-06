// SPDX-License-Identifier: CC0-1.0

//! WHICH of a request's problems a refusal of this service states, and in what order they
//! are decided.
//!
//! RULE: the input `JobArn` is read BEFORE the rest of the request is, so a `JobArn` that
//! is not an ARN at all is refused on that fact alone — the bare `Input arn <value> is
//! malformed` sentence, with no clause count in front of it and no clause for any other
//! constraint the same request broke, the `@required` request body included. An ARN that
//! cannot be parsed says nothing about what the rest of the request would have been checked
//! against. Once the ARN IS an ARN, one refusal states every constraint the request broke —
//! one clause per violation, counted and joined into the one `Message` the model declares.
//!
//! Rows differ along what the rule generalises over: WHICH other constraints the request
//! breaks (the `@length` maximum and minimum, the `CompletionStatus` value set, the absent
//! `@required` payload), how MANY of them it breaks (none, one, two), which member carries
//! them (`JobArn` itself, `TrajectoryId`, `Status`, `Body`), the shape of the refused ARN (a
//! bare token, another service's ARN, an ARN-shaped value with a bad field, a value past
//! `JobArn`'s own length maximum), the operation the request names (every one of the four
//! binds `JobArn`), and whether the ARN has text a sentence can name at all.
//!
//! Sources of the constraints each row breaks:
//! `smithy_query(query="operation",operation="CompleteRollout,UpdateReward,Sample,\
//! SampleWithResponseStream")` — `JobArn` `@length` min 1 max 256 plus the job-ARN
//! `@pattern`, `TrajectoryId` `@length` min 1 max 256, `Body` `@required` `@httpPayload`
//! `@sensitive` — and `smithy_query(query="shape",shape="CompletionStatus")` — the value
//! set `[ready, failed]`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    mounted_service, send, Reply, COMPLETE_ROLLOUT_PATH, JOB_ARN_HEADER, SAMPLE_PATH,
    SAMPLE_STREAM_PATH, TRAJECTORY_ID_HEADER, UPDATE_REWARD_PATH,
};

/// A `JobArn` satisfying every modelled constraint, so a row that varies another member
/// alone keeps the ARN out of the refusal.
fn valid_job_arn() -> String {
    crate::harness::minted_job_arn("AgentRFT", "run-1")
}

/// The framework's wording for an ARN-`@pattern` clause: the one sentence a refusal of this
/// service must NOT state, since it reports that class as a malformed ARN instead.
const PATTERN_REQUIREMENT: &str = "Member must satisfy regular expression pattern:";

/// The clause fragments the `TrajectoryId` `@length` bounds are stated with.
const OVER_THE_MAXIMUM: &str = "Member must have length less than or equal to 256";
const UNDER_THE_MINIMUM: &str = "Member must have length greater than or equal to 1";

/// The clause the `CompletionStatus` value set is stated with.
const VALUE_SET: &str = "Member must satisfy enum value set: [ready, failed]";

/// The clause an absent `@required` member is stated with, over the payload member's own
/// lowerCamel wire name — the member is `@sensitive`, so the clause shows no value.
const ABSENT_PAYLOAD: &str = "Value at 'body' failed to satisfy constraint: Member must not be null";

/// How this service words a `JobArn` that is not an ARN.
fn malformed_arn(value: &str) -> String {
    format!("Input arn {value} is malformed")
}

/// A `CompleteRollout` call, with `status` sent only when a row names one.
async fn complete_rollout(
    router: &MultiServiceRouter,
    job: &str,
    trajectory_id: &str,
    status: Option<&str>,
) -> Reply {
    let mut body = json!({ "TrajectoryId": trajectory_id, "ClientToken": "tok" });
    if let Some(status) = status {
        body["Status"] = Value::String(status.to_string());
    }
    send(
        router,
        COMPLETE_ROLLOUT_PATH,
        &[(JOB_ARN_HEADER, job), ("content-type", "application/json")],
        serde_json::to_vec(&body).expect("a serializable body"),
    )
    .await
}

/// An `UpdateReward` call.
async fn update_reward(router: &MultiServiceRouter, job: &str, trajectory_id: &str) -> Reply {
    let body = json!({ "TrajectoryId": trajectory_id, "Rewards": [1.0], "ClientToken": "tok" });
    send(
        router,
        UPDATE_REWARD_PATH,
        &[(JOB_ARN_HEADER, job), ("content-type", "application/json")],
        serde_json::to_vec(&body).expect("a serializable body"),
    )
    .await
}

/// A sampling call on either framing, both of which bind `TrajectoryId` to a header and the
/// whole request body to the `@required` `Body` member — so a row that sends NO payload
/// leaves that member absent.
async fn sample(
    router: &MultiServiceRouter,
    path: &str,
    job: &str,
    trajectory_id: &str,
    payload: Payload,
) -> Reply {
    let body = match payload {
        Payload::Sent => serde_json::to_vec(&json!({
            "messages": [{ "role": "user", "content": "go" }]
        }))
        .expect("a serializable payload"),
        Payload::Absent => Vec::new(),
    };
    send(
        router,
        path,
        &[
            (JOB_ARN_HEADER, job),
            (TRAJECTORY_ID_HEADER, trajectory_id),
            ("content-type", "application/json"),
        ],
        body,
    )
    .await
}

/// Whether a sampling row carries the request body its operation requires.
#[derive(Debug, Clone, Copy)]
enum Payload {
    Sent,
    Absent,
}

/// The envelope a refusal of `clauses` clauses opens with, as the shared constraint
/// renderer counts them.
fn counted(clauses: usize) -> String {
    if clauses == 1 {
        "1 validation error detected: ".to_string()
    } else {
        format!("{clauses} validation errors detected: ")
    }
}

/// Assert one refused answer is the 400 `ValidationException` this service models, and hand
/// back its `Message`.
fn validation_exception(case: &str, reply: &Reply) -> String {
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {} {:?} / {}",
        reply.status,
        reply.error_type,
        reply.text()
    );
    reply.message()
}

/// Assert one refused answer: the status, the error shape, the clause count the envelope
/// states, and every clause the request's broken constraints owe it.
fn refusal_states(case: &str, reply: &Reply, clauses: usize, stated: &[&str], absent: &[&str]) {
    let message = validation_exception(case, reply);
    assert!(
        message.starts_with(&counted(clauses)),
        "case {case:?}: expected the refusal to count its {clauses} clauses as {:?}, got {:?}",
        counted(clauses),
        message
    );
    for fragment in stated {
        assert!(
            message.contains(fragment),
            "case {case:?}: expected the refusal to state {fragment:?}, got {message:?}"
        );
    }
    for fragment in absent {
        assert!(
            !message.contains(fragment),
            "case {case:?}: expected the refusal NOT to state {fragment:?}, got {message:?}"
        );
    }
}

/// Every fragment a clause about ANOTHER member of the request would bring into the
/// sentence, none of which an unparseable ARN's refusal may state.
const OTHER_MEMBERS_CLAUSES: [&str; 8] = [
    "validation error",
    "at 'jobArn'",
    "at 'trajectoryId'",
    "at 'status'",
    "at 'body'",
    "Member must",
    "failed to satisfy constraint",
    PATTERN_REQUIREMENT,
];

/// RULE: a `JobArn` that is not an ARN at all is the WHOLE refusal — the bare malformed-ARN
/// sentence, whatever else the same request got wrong.
#[tokio::test]
async fn an_unparseable_arn_is_the_whole_refusal() {
    let not_an_arn = "not-a-valid-job-arn";
    let other_service = "arn:aws:bedrock:us-east-1:000000000000:job/AgentRFT/run-1";
    let bad_account = "arn:aws:sagemaker:us-east-1:12345:job/AgentRFT/run-1";
    let over_the_maximum = "t".repeat(257);
    // A `JobArn` over its own `@length` maximum AND outside the pattern: one member
    // breaking two constraints at once.
    let long_arn = "z".repeat(300);

    for (case, arn, reply) in [
        (
            "no payload at all, on Sample",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                sample(&router, SAMPLE_PATH, not_an_arn, "traj-1", Payload::Absent).await
            },
        ),
        (
            "no payload at all, on SampleWithResponseStream",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                sample(
                    &router,
                    SAMPLE_STREAM_PATH,
                    not_an_arn,
                    "traj-1",
                    Payload::Absent,
                )
                .await
            },
        ),
        (
            "no payload and a trajectory id over the maximum, on Sample",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                sample(
                    &router,
                    SAMPLE_PATH,
                    not_an_arn,
                    &over_the_maximum,
                    Payload::Absent,
                )
                .await
            },
        ),
        (
            "a trajectory id over the maximum, on Sample",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                sample(
                    &router,
                    SAMPLE_PATH,
                    not_an_arn,
                    &over_the_maximum,
                    Payload::Sent,
                )
                .await
            },
        ),
        (
            "a trajectory id over the maximum, on SampleWithResponseStream",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                sample(
                    &router,
                    SAMPLE_STREAM_PATH,
                    not_an_arn,
                    &over_the_maximum,
                    Payload::Sent,
                )
                .await
            },
        ),
        (
            "the trajectory id and the status, on CompleteRollout",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                complete_rollout(&router, not_an_arn, &over_the_maximum, Some("bogus-status")).await
            },
        ),
        (
            "a status in the wrong case, on CompleteRollout",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                complete_rollout(&router, not_an_arn, "traj-1", Some("Ready")).await
            },
        ),
        (
            "a trajectory id under the minimum, on CompleteRollout",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                complete_rollout(&router, not_an_arn, "", Some("ready")).await
            },
        ),
        (
            "an absent status, on CompleteRollout",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                complete_rollout(&router, not_an_arn, "traj-1", None).await
            },
        ),
        (
            "the trajectory id, on UpdateReward",
            not_an_arn,
            {
                let (_engine, router) = mounted_service();
                update_reward(&router, not_an_arn, &over_the_maximum).await
            },
        ),
        (
            "an ARN past JobArn's own length maximum, with a bad status",
            long_arn.as_str(),
            {
                let (_engine, router) = mounted_service();
                complete_rollout(&router, &long_arn, "traj-1", Some("bogus-status")).await
            },
        ),
        (
            "another service's ARN, with a trajectory id over the maximum",
            other_service,
            {
                let (_engine, router) = mounted_service();
                update_reward(&router, other_service, &over_the_maximum).await
            },
        ),
        (
            "an ARN-shaped value with a bad account id, with no payload",
            bad_account,
            {
                let (_engine, router) = mounted_service();
                sample(&router, SAMPLE_PATH, bad_account, "traj-1", Payload::Absent).await
            },
        ),
    ] {
        let message = validation_exception(case, &reply);
        assert_eq!(
            message,
            malformed_arn(arn),
            "case {case:?}: expected the malformed-ARN sentence alone, got {message:?}"
        );
        // Nothing of the clauses the rest of the request would have owed reaches it: not
        // the shared renderer's count, and no clause about any member.
        for fragment in OTHER_MEMBERS_CLAUSES {
            assert!(
                !message.contains(fragment),
                "case {case:?}: expected the refusal NOT to state {fragment:?}, got {message:?}"
            );
        }
    }
}

/// RULE: once the `JobArn` IS an ARN, one refusal states a clause for EVERY modelled
/// constraint the request broke, counted and joined into one `Message` — the absent
/// `@required` payload among them.
#[tokio::test]
async fn every_broken_constraint_is_reported_once_the_arn_parses() {
    let job = valid_job_arn();
    let over_the_maximum = "t".repeat(257);

    for (case, clauses, stated, reply) in [
        (
            "no payload at all, on Sample",
            1,
            vec![ABSENT_PAYLOAD],
            {
                let (_engine, router) = mounted_service();
                sample(&router, SAMPLE_PATH, &job, "traj-1", Payload::Absent).await
            },
        ),
        (
            "no payload at all, on SampleWithResponseStream",
            1,
            vec![ABSENT_PAYLOAD],
            {
                let (_engine, router) = mounted_service();
                sample(&router, SAMPLE_STREAM_PATH, &job, "traj-1", Payload::Absent).await
            },
        ),
        (
            "no payload and a trajectory id over the maximum, on Sample",
            2,
            vec!["at 'trajectoryId'", OVER_THE_MAXIMUM, ABSENT_PAYLOAD],
            {
                let (_engine, router) = mounted_service();
                sample(
                    &router,
                    SAMPLE_PATH,
                    &job,
                    &over_the_maximum,
                    Payload::Absent,
                )
                .await
            },
        ),
        (
            "a trajectory id over the maximum, on Sample",
            1,
            vec!["at 'trajectoryId'", OVER_THE_MAXIMUM],
            {
                let (_engine, router) = mounted_service();
                sample(&router, SAMPLE_PATH, &job, &over_the_maximum, Payload::Sent).await
            },
        ),
        (
            "the trajectory id and the status, on CompleteRollout",
            2,
            vec![
                "at 'trajectoryId'",
                OVER_THE_MAXIMUM,
                "at 'status'",
                VALUE_SET,
            ],
            {
                let (_engine, router) = mounted_service();
                complete_rollout(&router, &job, &over_the_maximum, Some("bogus-status")).await
            },
        ),
        (
            "a trajectory id under the minimum, on CompleteRollout",
            1,
            vec!["at 'trajectoryId'", UNDER_THE_MINIMUM],
            {
                let (_engine, router) = mounted_service();
                complete_rollout(&router, &job, "", Some("ready")).await
            },
        ),
        (
            "the trajectory id, on UpdateReward",
            1,
            vec!["at 'trajectoryId'", OVER_THE_MAXIMUM],
            {
                let (_engine, router) = mounted_service();
                update_reward(&router, &job, &over_the_maximum).await
            },
        ),
    ] {
        // The ARN parsed, so nothing about it is in the sentence.
        refusal_states(
            case,
            &reply,
            clauses,
            &stated,
            &["Input arn ", PATTERN_REQUIREMENT],
        );
    }
}

/// RULE: a refused ARN with no text a sentence can NAME is refused in the framework's own
/// clauses, which quote the value and state every requirement it missed — so the other
/// members' clauses are stated beside them, counted as any other.
#[tokio::test]
async fn an_arn_with_no_text_to_name_keeps_the_frameworks_clauses() {
    let over_the_maximum = "t".repeat(257);

    // An ARN with no text a sentence can name cannot be reported as a malformed ARN at all
    // ("Input arn  is malformed" states neither the value nor the requirement), so the walk's
    // own clauses stand — the `@length` minimum as well as the pattern for the empty value —
    // and the trajectory clause is counted beside them.
    for (case, arn, arn_clauses, arn_stated) in [
        (
            "an empty ARN header",
            String::new(),
            2,
            vec!["at 'jobArn'", UNDER_THE_MINIMUM, PATTERN_REQUIREMENT],
        ),
        (
            "an ARN of one space",
            " ".to_string(),
            1,
            vec!["at 'jobArn'", PATTERN_REQUIREMENT],
        ),
        (
            "an ARN of three spaces",
            "   ".to_string(),
            1,
            vec!["at 'jobArn'", PATTERN_REQUIREMENT],
        ),
    ] {
        let (_engine, router) = mounted_service();
        let reply = complete_rollout(&router, &arn, &over_the_maximum, Some("ready")).await;
        let mut stated = arn_stated;
        stated.push("at 'trajectoryId'");
        stated.push(OVER_THE_MAXIMUM);
        refusal_states(case, &reply, arn_clauses + 1, &stated, &["Input arn "]);
    }
}

/// RULE (the control): a request inside every modelled constraint is not refused for its
/// values at all — what happens next is about the job it names, not about the request.
#[tokio::test]
async fn a_request_inside_every_constraint_is_not_refused_for_its_values() {
    let (_engine, router) = mounted_service();
    let reply = complete_rollout(&router, &valid_job_arn(), "traj-1", Some("ready")).await;
    assert!(
        reply.status != 400,
        "case \"a valid request\": expected no ValidationException, got {} / {}",
        reply.status,
        reply.text()
    );
}
