// SPDX-License-Identifier: CC0-1.0

//! What a State Manager association's `ScheduleOffset` needs to be served.
//!
//! RULE: an offset is "the number of days to wait after the scheduled day to run an
//! association", and "to use offsets, you must specify the `ApplyOnlyAtCronInterval`
//! parameter. This option tells the system not to run an association immediately after you
//! create it" (`smithy_query(query="doc", shape="CreateAssociationRequest",
//! member="ScheduleOffset")`) — so a write that names an offset without that option is
//! refused `ValidationException` (HTTP 400: the two members cannot hold together, which no
//! modelled failure of the operation reports) and persists nothing, while the same write with
//! the option is served and the offset round-trips through a read of the association.
//!
//! The rule is held by every write of an association: the single create, each entry of a
//! batch create, and an update. The rows span the axis it generalises over — the offset's
//! own value across the modelled range (`ScheduleOffset`, range 1..6), the schedule form the
//! association carries (a cron expression, a rate expression, none at all) and which write
//! names the offset.
//!
//! Every case goes through the front door a client uses — the harness in
//! `all/state_manager_associations.rs` dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router — so nothing
//! reaches into the state struct and every read follows a write.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::state_manager_associations::{call, create, error_code, service, AGENT};

/// The error class a `ScheduleOffset` that cannot hold with the rest of the request is
/// refused with: the two members cannot hold together, which no modelled failure of the
/// operation reports, so it is answered as a bad request (HTTP 400 `ValidationException`).
const INVALID_SCHEDULE: &str = "ValidationException";

/// The sentence this refusal states, naming the member and the option it needs.
const OFFSET_NEEDS_THE_OPTION: &str =
    "ScheduleOffset is not supported for non ApplyOnlyAtCronInterval associations.";

/// The published bounds of the member, from the model (`ScheduleOffset`, range 1..6): a row
/// covers each bound and one value inside them.
const OFFSETS: &[i64] = &[1, 3, 6];

/// The schedule forms an association carries, as `(case, the ScheduleExpression or none)`.
const SCHEDULES: &[(&str, Option<&str>)] = &[
    ("a cron schedule", Some("cron(30 23 ? * TUE#3 *)")),
    ("a cron schedule naming a day of the month", Some("cron(0 2 15 * ? *)")),
    ("a rate schedule", Some("rate(12 hours)")),
    ("no schedule at all", None),
];

/// A create body: the document, the schedule the row carries, and the offset and option the
/// case names.
fn body(
    name: &str,
    schedule: Option<&str>,
    offset: Option<i64>,
    apply_only_at_cron_interval: Option<bool>,
) -> Value {
    let mut body = json!({ "Name": name, "AssociationName": "sim2real-offset" });
    if let Some(schedule) = schedule {
        body["ScheduleExpression"] = json!(schedule);
    }
    if let Some(offset) = offset {
        body["ScheduleOffset"] = json!(offset);
    }
    if let Some(flag) = apply_only_at_cron_interval {
        body["ApplyOnlyAtCronInterval"] = json!(flag);
    }
    body
}

/// The refusal a write naming an offset without the option must answer.
fn assert_offset_refused(case: &str, status: u16, response: &Value) {
    assert_eq!(
        status, 400,
        "case {case}: the write must be refused, got {status} {response}"
    );
    assert_eq!(
        error_code(response),
        INVALID_SCHEDULE,
        "case {case}: expected {INVALID_SCHEDULE}, got {response}"
    );
    let message = response["Message"]
        .as_str()
        .or_else(|| response["message"].as_str())
        .unwrap_or_default();
    assert_eq!(
        message, OFFSET_NEEDS_THE_OPTION,
        "case {case}: expected {OFFSET_NEEDS_THE_OPTION:?}, got {message:?}"
    );
}

/// How many associations the Region holds, read through this service's own listing.
async fn association_count(router: &MultiServiceRouter, case: &str) -> usize {
    let (status, response) = call(router, "ListAssociations", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case}: ListAssociations must succeed, got {status} {response}"
    );
    response["Associations"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

/// A create naming an offset is served only with `ApplyOnlyAtCronInterval` true, whatever
/// the offset and whatever schedule the association carries — and a refused create persists
/// no association at all.
#[tokio::test]
async fn a_create_takes_an_offset_only_with_the_cron_interval_option() {
    let (router, _engine) = service();

    for (schedule_case, schedule) in SCHEDULES {
        for offset in OFFSETS {
            // Served: the offset with the option that keeps the association to its schedule.
            let case = format!("{schedule_case} with an offset of {offset} and the option");
            let (status, response) = create(
                &router,
                &body(AGENT, *schedule, Some(*offset), Some(true)),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case}: the create must succeed, got {status} {response}"
            );
            let description = response["AssociationDescription"].clone();
            assert_eq!(
                (
                    description["ScheduleOffset"].clone(),
                    description["ApplyOnlyAtCronInterval"].clone()
                ),
                (json!(offset), json!(true)),
                "case {case}: the create reports the offset it persisted, got {description}"
            );
            let association_id = description["AssociationId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: no AssociationId in {description}"))
                .to_string();
            let (status, read) = call(
                &router,
                "DescribeAssociation",
                &json!({ "AssociationId": association_id }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case}: the read must succeed, got {status} {read}"
            );
            assert_eq!(
                read["AssociationDescription"]["ScheduleOffset"],
                json!(offset),
                "case {case}: the offset round-trips through a read, got {read}"
            );

            // Refused: the same offset with the option false, and with it unnamed at all —
            // the member is modelled with a default of false, so both are the same request.
            let held = association_count(&router, &case).await;
            for (option_case, flag) in [("false", Some(false)), ("unnamed", None)] {
                let case = format!("{schedule_case} with an offset of {offset}, the option {option_case}");
                let (status, response) =
                    create(&router, &body(AGENT, *schedule, Some(*offset), flag)).await;
                assert_offset_refused(&case, status, &response);
                assert_eq!(
                    association_count(&router, &case).await,
                    held,
                    "case {case}: a refused create persists no association"
                );
            }
        }

        // A write naming NO offset is served with the option either way: the rule is about
        // the offset, not about the option.
        for (option_case, flag) in [("the option true", Some(true)), ("the option false", Some(false)), ("neither", None)] {
            let case = format!("{schedule_case} with no offset and {option_case}");
            let (status, response) = create(&router, &body(AGENT, *schedule, None, flag)).await;
            assert_eq!(
                status, 200,
                "case {case}: the create must succeed, got {status} {response}"
            );
            assert!(
                response["AssociationDescription"]
                    .get("ScheduleOffset")
                    .is_none_or(Value::is_null),
                "case {case}: an association that named no offset reports none, got {response}"
            );
        }
    }
}

/// An ENTRY of a batch create is held to the same rule, and the batch reports that entry as
/// failed beside the entries it did create.
#[tokio::test]
async fn a_batch_entry_takes_an_offset_only_with_the_cron_interval_option() {
    let (router, _engine) = service();

    let (status, response) = call(
        &router,
        "CreateAssociationBatch",
        &json!({
            "Entries": [
                { "Name": AGENT, "ScheduleExpression": "cron(0 2 ? * SUN *)",
                  "ScheduleOffset": 2, "ApplyOnlyAtCronInterval": true },
                { "Name": AGENT, "ScheduleExpression": "cron(0 3 ? * SUN *)",
                  "ScheduleOffset": 2 },
                { "Name": AGENT, "AssociationName": "no-offset-at-all" },
            ]
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the batch must be served, got {status} {response}"
    );
    let successful = response["Successful"].as_array().cloned().unwrap_or_default();
    let failed = response["Failed"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        (successful.len(), failed.len()),
        (2, 1),
        "case a batch of three: the entry naming an offset without the option is the one that \
         fails, got {response}"
    );
    assert_eq!(
        failed[0]["Message"].as_str(),
        Some(OFFSET_NEEDS_THE_OPTION),
        "case a batch of three: the failed entry states the rule, got {}",
        failed[0]
    );
    assert_eq!(
        failed[0]["Entry"]["ScheduleOffset"],
        json!(2),
        "case a batch of three: the failed entry is the one that named the offset, got {}",
        failed[0]
    );
}

/// An UPDATE that names an offset is held to the same rule, and a refused update leaves the
/// association on the version it was already applying.
#[tokio::test]
async fn an_update_takes_an_offset_only_with_the_cron_interval_option() {
    let (router, _engine) = service();

    let created = create(
        &router,
        &body(AGENT, Some("cron(0 2 ? * SUN *)"), None, Some(false)),
    )
    .await;
    assert_eq!(
        created.0, 200,
        "the association must be created, got {} {}",
        created.0, created.1
    );
    let association_id = created.1["AssociationDescription"]["AssociationId"]
        .as_str()
        .unwrap_or_else(|| panic!("no AssociationId in {}", created.1))
        .to_string();

    // Refused: an update naming an offset without the option.
    for (case, flag) in [("the option false", Some(false)), ("the option unnamed", None)] {
        let mut update = json!({ "AssociationId": association_id, "ScheduleOffset": 4 });
        if let Some(flag) = flag {
            update["ApplyOnlyAtCronInterval"] = json!(flag);
        }
        let (status, response) = call(&router, "UpdateAssociation", &update).await;
        assert_offset_refused(case, status, &response);
        let (status, read) = call(
            &router,
            "DescribeAssociation",
            &json!({ "AssociationId": association_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: the read must succeed, got {status} {read}"
        );
        let description = &read["AssociationDescription"];
        assert_eq!(
            (
                description["AssociationVersion"].clone(),
                description.get("ScheduleOffset").cloned()
            ),
            (json!("1"), None),
            "case {case}: a refused update leaves the version in force untouched, got {read}"
        );
    }

    // Served: the same update with the option.
    let (status, response) = call(
        &router,
        "UpdateAssociation",
        &json!({
            "AssociationId": association_id,
            "ScheduleOffset": 4,
            "ApplyOnlyAtCronInterval": true,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the update with the option: it must succeed, got {status} {response}"
    );
    assert_eq!(
        (
            response["AssociationDescription"]["ScheduleOffset"].clone(),
            response["AssociationDescription"]["AssociationVersion"].clone()
        ),
        (json!(4), json!("2")),
        "case the update with the option: it applies a new version carrying the offset, got \
         {response}"
    );
}
