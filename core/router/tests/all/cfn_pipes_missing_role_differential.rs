// SPDX-License-Identifier: CC0-1.0

//! The PERMISSION DIFFERENTIAL of the deployment in
//! [`crate::cfn_declared_pipe_delivers_to_a_long_polling_consumer`]: what the pipe whose
//! execution role admits the calls that MOVE a record does, beside what the pipe whose role
//! withholds the record-taking call does, over the resources of ONE stack.
//!
//! RULE: **a pipe's execution role decides every call its stages make, and nothing else does —
//! so a pipe whose role admits the source's `sqs:ReceiveMessage`/`sqs:DeleteMessage` and the
//! target's `lambda:InvokeFunction` delivers its source record and consumes it, while a pipe
//! whose role grants only a source call that does NOT take the records
//! (`sqs:GetQueueAttributes`) is still ACCEPTED by `CreatePipe`, comes to rest in a startup
//! state `DescribePipe` reports (`RUNNING`, `START_FAILED` or `CREATE_FAILED`), invokes its
//! target zero times, and leaves its record AVAILABLE for retrieval on its own source with
//! nothing in flight.**
//!
//! `CreatePipe` does not decide this: neither its model nor the service's documented behaviour
//! makes the call validate that the `RoleArn` can poll the `Source`, so a role that withholds
//! the record-taking call alone is a pipe that exists and moves nothing — which is why the
//! withheld leg is graded against the DELIVERING one and never on its own. "Nothing arrived"
//! means "correctly withheld" only once something else arrived through the same wiring; a pipe
//! that never ran at all answers the negative leg identically.
//!
//! What is new here against [`crate::pipes_sqs_source_lambda_target_delivery`], which spans the
//! roles that withhold the source's receive beside one that withholds every source call: the
//! role driven here grants EXACTLY the one source call that is not the record-taking one, which
//! is the shape that separates "the pipe could not reach its source at all" (it cannot be
//! brought up) from "the pipe may look at its source and not take from it" (it comes up and
//! moves nothing) — and it is created through `CreatePipe` over the resources a CloudFormation
//! deployment published, which is how a client builds this differential.
//!
//! Every wait is on a CONDITION with a generous deadline, and nothing asserts on elapsed time.

use std::time::Instant;

use serde_json::json;

use crate::cfn_declared_pipe_delivers_to_a_long_polling_consumer::{
    build_router, collected, counted, deployed, drained, driven, pipes, published, send,
    settled_pipe, template, AVAILABLE, IN_FLIGHT, LOOK_AGAIN, QUIET, TERMINAL_STARTUP_STATES,
};

/// The `WaitTimeSeconds` the positive control's consumer reads with: its poll is in flight
/// before the record is sent, which is how a client watching a queue reads one.
const LONG_POLL_SECONDS: i32 = 5;

/// RULE: over one deployment, the well-permissioned pipe delivers and consumes its record, and
/// the pipe created beside it whose role grants only `sqs:GetQueueAttributes` on its own source
/// is accepted, rests in a startup state, forwards nothing and leaves its record available.
#[test]
fn an_under_permissioned_pipe_withholds_what_the_declared_pipe_delivers() {
    driven("cfn-declared-pipe-permission-differential", || {
        Box::pin(async move {
            let router = build_router();
            let prefix = "declared-pipe-differential";
            let case = "the permission differential over one deployment";
            let outputs =
                deployed(&router, case, &format!("{prefix}-stack"), &template(prefix)).await;
            let good_source = published(&outputs, case, "SourceQueueGoodUrl");
            let good_result = published(&outputs, case, "ResultQueueGoodUrl");
            let bad_source_url = published(&outputs, case, "SourceQueueBadUrl");
            let bad_source_arn = published(&outputs, case, "SourceQueueBadArn");
            let bad_result = published(&outputs, case, "ResultQueueBadUrl");
            let bad_role = published(&outputs, case, "PipeRoleBadArn");
            let bad_target = published(&outputs, case, "ForwarderFunctionBadArn");

            // The positive control: the declared pipe delivers, observed by a consumer whose long
            // poll was already in flight when the record was sent.
            let good_marker = format!("{prefix}-good");
            let wanted = [good_marker.clone()];
            let reading = collected(
                &router,
                case,
                &good_result,
                Some(LONG_POLL_SECONDS),
                &wanted,
            );
            let sending = send(&router, case, &good_source, &good_marker);
            let (seen, ()) = tokio::join!(reading, sending);
            assert!(
                seen.contains(&good_marker),
                "case {case:?}: expected the declared pipe to deliver {good_marker:?}, the result \
                 queue handed over {seen:?}"
            );

            // The under-permissioned pipe, created through `CreatePipe` over the same stack's
            // resources. Nothing about its role makes the call fail: the pipe is accepted and
            // settles in a startup state of the model's own `PipeState`.
            let bad_pipe = format!("{prefix}-bad-pipe");
            let (status, created) = pipes(
                &router,
                "POST",
                &bad_pipe,
                Some(&json!({
                    "RoleArn": bad_role,
                    "Source": bad_source_arn,
                    "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
                    "Target": bad_target,
                    "TargetParameters": {
                        "LambdaFunctionParameters": { "InvocationType": "REQUEST_RESPONSE" },
                    },
                })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreatePipe({bad_pipe:?}) must be accepted, got {status} {created}"
            );
            let (bad_state, bad_reason) =
                settled_pipe(&router, case, &bad_pipe, &TERMINAL_STARTUP_STATES).await;
            assert!(
                TERMINAL_STARTUP_STATES.contains(&bad_state.as_str()),
                "case {case:?}: expected {bad_pipe:?} to rest in one of \
                 {TERMINAL_STARTUP_STATES:?}, it reports {bad_state:?} ({bad_reason:?})"
            );

            // Its record is never forwarded, however long its result queue is watched.
            let bad_marker = format!("{prefix}-bad");
            send(&router, case, &bad_source_url, &bad_marker).await;
            let watching_until = Instant::now() + QUIET;
            let mut forwarded: Vec<String> = Vec::new();
            while Instant::now() < watching_until {
                forwarded.extend(drained(&router, case, &bad_result, None).await);
                tokio::time::sleep(LOOK_AGAIN).await;
            }
            assert!(
                !forwarded.contains(&bad_marker),
                "case {case:?}: expected no invocation for the pipe that may not take its \
                 source's records, its result queue handed over {forwarded:?}"
            );

            // And the record is still AVAILABLE on its source with nothing in flight, which is
            // what says the queue can still hand it to another consumer.
            let available = counted(&router, case, &bad_source_url, AVAILABLE).await;
            let in_flight = counted(&router, case, &bad_source_url, IN_FLIGHT).await;
            assert_eq!(
                (available, in_flight),
                (1, 0),
                "case {case:?}: expected the record still available on the under-permissioned \
                 source with nothing in flight, got {AVAILABLE}={available} \
                 {IN_FLIGHT}={in_flight}"
            );
            let waiting = drained(&router, case, &bad_source_url, None).await;
            assert!(
                waiting.contains(&bad_marker),
                "case {case:?}: expected the source to hand {bad_marker:?} to another consumer, \
                 its receive answered {waiting:?}"
            );
        })
    });
}
