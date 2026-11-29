// SPDX-License-Identifier: CC0-1.0

//! The WORDING `StopCrawlerSchedule` refuses a crawler with no scheduler running with.
//!
//! The rule under test: the refusal of a suspend on a crawler whose schedule is not running
//! is the service's own fixed sentence — `Scheduler is already stopped.` — carried by the
//! operation's modelled `SchedulerNotRunningException` at HTTP 400. The sentence states the
//! condition and interpolates NOTHING of the request: not the crawler the call addressed,
//! not its schedule state, not its Region or account. So every crawler earns the same
//! message, and a client matching on it matches whatever it addressed.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the form
//! and length of the crawler's name, how the crawler came to carry no cron expression, and
//! how many times the refused call is repeated. A crawler that DOES carry a cron expression
//! is served instead, which is what tells the refusal apart from a blanket one.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok};

/// The whole message this refusal carries: fixed text with no variable part.
const ALREADY_STOPPED: &str = "Scheduler is already stopped.";

/// The error code it is refused under: the `SchedulerNotRunningException` the operation
/// models ("the specified scheduler is not running"),
/// `smithy_query operation=StopCrawlerSchedule`.
const NOT_RUNNING_CODE: &str = "SchedulerNotRunningException";

/// The role every crawler here carries, which no call of this suite touches.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/AWSGlueServiceRole-stopword";

/// A cron expression the service accepts: "to run something every day at 12:15 UTC, you
/// would specify: `cron(15 12 * * ? *)`" (`Schedule$ScheduleExpression`).
const CRON: &str = "cron(15 12 * * ? *)";

/// The longest `NameString` the model accepts, which is what
/// `StopCrawlerScheduleRequest$CrawlerName` targets: "len 1..255"
/// (`smithy_query operation=StopCrawlerSchedule`).
const MAX_NAME_LENGTH: usize = 255;

/// Create `name`, with `schedule` when one is given.
async fn create_crawler(router: &MultiServiceRouter, name: &str, schedule: Option<&str>) {
    let mut body = json!({
        "Name": name,
        "Role": ROLE_ARN,
        "DatabaseName": "analytics",
        "Targets": { "S3Targets": [{ "Path": "s3://crawler-bucket/data/" }] },
    });
    if let Some(schedule) = schedule {
        body["Schedule"] = json!(schedule);
    }
    ok(router, "CreateCrawler", &body).await;
}

/// `StopCrawlerSchedule` for `name`, as `(status, body)`.
async fn stop_schedule(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    call(router, "StopCrawlerSchedule", &json!({ "CrawlerName": name })).await
}

/// The `Crawler` structure `GetCrawler` reports for `name`.
async fn get_crawler(router: &MultiServiceRouter, name: &str) -> Value {
    ok(router, "GetCrawler", &json!({ "Name": name })).await["Crawler"].clone()
}

/// How the crawler came to carry no cron expression.
#[derive(Clone, Copy, Debug)]
enum Unscheduled {
    /// The create carried none.
    CreatedWithout,
    /// The create carried one and `UpdateCrawlerSchedule` carrying no expression removed
    /// it.
    ScheduleRemoved,
}

/// A crawler with no scheduler running earns the fixed sentence, whatever its name and
/// however it came to carry no cron expression — and the repeat of the call earns exactly
/// the same answer.
///
/// The rows differ along the name's form and length and along how the crawler came to be
/// unscheduled.
#[tokio::test]
async fn the_refusal_states_the_fixed_sentence_and_names_no_crawler() {
    let longest = "c".repeat(MAX_NAME_LENGTH);
    // (case, the crawler's name, how it came to carry no expression)
    let cases: Vec<(&str, String, Unscheduled)> = vec![
        (
            // The recorded shape: a crawler created with no schedule at all.
            "created with no schedule",
            "stopword-bare".to_string(),
            Unscheduled::CreatedWithout,
        ),
        (
            "a single-character name",
            "c".to_string(),
            Unscheduled::CreatedWithout,
        ),
        (
            "a name at the modelled length bound",
            longest,
            Unscheduled::CreatedWithout,
        ),
        (
            "a name carrying dots and dashes",
            "stopword.bare-2".to_string(),
            Unscheduled::CreatedWithout,
        ),
        (
            "a crawler whose schedule was removed again",
            "stopword-removed".to_string(),
            Unscheduled::ScheduleRemoved,
        ),
    ];

    for (case, name, how) in &cases {
        let router = emulator();
        match how {
            Unscheduled::CreatedWithout => create_crawler(&router, name, None).await,
            Unscheduled::ScheduleRemoved => {
                create_crawler(&router, name, Some(CRON)).await;
                ok(
                    &router,
                    "UpdateCrawlerSchedule",
                    &json!({ "CrawlerName": name }),
                )
                .await;
            }
        }

        let before = get_crawler(&router, name).await;
        for attempt in 0..3 {
            let (status, body) = stop_schedule(&router, name).await;
            assert_eq!(
                status, 400,
                "case {case} attempt {attempt}: expected 400, got {status} with {body}"
            );
            assert!(
                error_code(&body).contains(NOT_RUNNING_CODE),
                "case {case} attempt {attempt}: expected {NOT_RUNNING_CODE}, got {body}"
            );
            let message = error_message(&body);
            // Equality with the fixed sentence is what says nothing of the request is
            // interpolated: a name, a state or a Region in it would fail this.
            assert_eq!(
                message, ALREADY_STOPPED,
                "case {case} attempt {attempt}: expected the fixed sentence, got {message:?}"
            );

            let after = get_crawler(&router, name).await;
            assert_eq!(
                after, before,
                "case {case} attempt {attempt}: a refused suspend must change nothing, \
                 expected {before}, got {after}"
            );
        }
    }
}

/// Every unscheduled crawler earns the SAME message, and a crawler that carries a cron
/// expression is served instead: the sentence belongs to the condition, not to the crawler.
#[tokio::test]
async fn one_sentence_serves_every_crawler_while_a_scheduled_one_is_served() {
    let router = emulator();
    let unscheduled = ["stopword-a", "stopword-b", "stopword-c"];
    for name in unscheduled {
        create_crawler(&router, name, None).await;
    }

    let mut messages: Vec<String> = Vec::new();
    for name in unscheduled {
        let (status, body) = stop_schedule(&router, name).await;
        assert_eq!(
            status, 400,
            "case {name}: expected 400, got {status} with {body}"
        );
        messages.push(error_message(&body));
    }
    assert!(
        messages.iter().all(|message| message == ALREADY_STOPPED),
        "every unscheduled crawler must earn the one sentence, got {messages:?}"
    );

    // A crawler that DOES carry an expression has a scheduler to stop: the call is served,
    // the schedule reads back NOT_SCHEDULED, and the expression is preserved.
    create_crawler(&router, "stopword-scheduled", Some(CRON)).await;
    let (status, body) = stop_schedule(&router, "stopword-scheduled").await;
    assert_eq!(
        status, 200,
        "case a scheduled crawler: the suspend must be served, got {status} with {body}"
    );
    let crawler = get_crawler(&router, "stopword-scheduled").await;
    assert_eq!(
        crawler["Schedule"]["ScheduleExpression"].as_str(),
        Some(CRON),
        "case a scheduled crawler: the expression must be preserved, got {crawler}"
    );
    assert_eq!(
        crawler["Schedule"]["State"].as_str(),
        Some("NOT_SCHEDULED"),
        "case a scheduled crawler: the schedule must read back suspended, got {crawler}"
    );
}
