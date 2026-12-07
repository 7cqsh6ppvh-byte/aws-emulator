// SPDX-License-Identifier: CC0-1.0

//! What a read of a usage plan's usage data is INDEXED by: the API keys the plan METERS.
//!
//! The RULE under test: **the usage data a plan reports is "indexed over the API keys in a
//! usage plan" (`Usage$items`), so every key the plan meters carries a daily log over the
//! interval asked about — one `[used quota, remaining quota]` entry per day, zero used and
//! the period's whole remaining budget for a day it sent nothing on — and a key the plan does
//! NOT meter carries none.** What the interval decides is what each entry SAYS, not which
//! keys appear: a key that has sent nothing at all is still a key of the plan, and a client
//! reading the report to see what a key has spent has to find that key in it.
//!
//! Why it matters: a client that provisions metering and then reads the usage of the key it
//! just associated — to show a dashboard, to bill, or to wait until the association is
//! observable before calling the stage — reads the plan's own index. A report that leaves out
//! every key with no traffic answers such a client with nothing it can tell apart from a
//! plan that meters no keys at all, so it waits for a key that never appears.
//!
//! The rows differ along what the rule generalises over: the quota's period (`DAY`, `WEEK`,
//! `MONTH`, and a plan that declares no quota at all), its limit and `offset`, how many keys
//! the plan meters, how many requests each of those keys sent (none, one, several), and how
//! wide the interval is (one day, and three days of which two are still to come). The
//! controls beside the table are the other half of the rule: a key the plan stopped metering
//! leaves the index, and a `keyId` the request names narrows the report to that key alone —
//! including when that key sent nothing.
//!
//! The harness — the emulator, the metered api, the keys, the plan and the report reader — is
//! the `usage_plan_usage_report` suite's, reused rather than stood up a second time.

use serde_json::{json, Value};

use crate::rest_api_lifecycle::{assert_failure, Gateway};
use crate::usage_plan_usage_report::{
    api_key, date, get_usage, indexed_keys, log_of, metered_api, metering_plan, plus, send_one,
    today,
};

/// One row: the plan's quota, what each key it meters sent, how wide the interval is, and the
/// budget the metering period opens with.
struct Row {
    case: &'static str,
    /// The plan's `quota` member, `None` for a plan created without one.
    quota: Option<Value>,
    /// How many requests each metered key sends — one entry per key the plan meters, so a
    /// `0` is a key the plan meters that has sent nothing at all.
    sent: &'static [i64],
    /// How many days the interval covers, counted from the day usage is counted on.
    days: u64,
    /// What the metering period admits of the plan's quota: its `limit` less the `offset`
    /// subtracted in the initial period, and zero for a plan metering no quota — which has
    /// no budget to count down, so its remaining is reported as `QuotaSettings$limit`'s own
    /// default of zero.
    budget: i64,
    /// The entry each LATER day of the interval carries, for a row whose interval covers more
    /// than one day: a `DAY` quota starts a metering period per day, so a later day opens with
    /// the whole budget again however much the first spent.
    later: [i64; 2],
}

fn rows() -> Vec<Row> {
    vec![
    Row {
        case: "a daily quota and one key that has sent nothing at all",
        quota: Some(json!({ "limit": 10, "offset": 0, "period": "DAY" })),
        sent: &[0],
        days: 1,
        budget: 10,
        later: [0, 10],
    },
    Row {
        case: "a daily quota, two keys of which one sent and one did not, over three days",
        quota: Some(json!({ "limit": 5, "offset": 0, "period": "DAY" })),
        sent: &[2, 0],
        days: 3,
        budget: 5,
        later: [0, 5],
    },
    Row {
        case: "a weekly quota with an offset, an idle key beside a spending one",
        quota: Some(json!({ "limit": 500, "offset": 6, "period": "WEEK" })),
        sent: &[0, 1],
        days: 1,
        budget: 494,
        later: [0, 494],
    },
    Row {
        case: "a monthly quota of one request, unspent",
        quota: Some(json!({ "limit": 1, "offset": 0, "period": "MONTH" })),
        sent: &[0],
        days: 1,
        budget: 1,
        later: [0, 1],
    },
    Row {
        case: "a plan that declares no quota at all, three keys of which two are idle",
        quota: None,
        sent: &[0, 3, 0],
        days: 1,
        budget: 0,
        later: [0, 0],
    },
    Row {
        case: "a daily quota of no requests at all, which admits none and still indexes its \
               key",
        quota: Some(json!({ "limit": 0, "offset": 0, "period": "DAY" })),
        sent: &[0],
        days: 1,
        budget: 0,
        later: [0, 0],
    },
    ]
}

/// The daily log one key of `row` must report: the day usage is counted on carries what that
/// key sent and what the period has left after it, and every later day of the interval carries
/// the row's own later entry.
fn expected_log(row: &Row, sent: i64) -> Vec<Vec<i64>> {
    let left = (row.budget - sent).max(0);
    let mut entries = vec![vec![sent, left]];
    for _ in 1..row.days {
        entries.push(row.later.to_vec());
    }
    entries
}

#[tokio::test]
async fn every_key_a_plan_meters_is_indexed_whether_or_not_it_sent_anything() {
    let gateway = Gateway::new();
    let api = metered_api(&gateway, "usage-index-table").await;
    let from = today();

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let mut keys = Vec::new();
        for (n, _) in row.sent.iter().enumerate() {
            keys.push(api_key(&gateway, case, index * 10 + n).await);
        }
        let key_ids: Vec<String> = keys.iter().map(|(id, _)| id.clone()).collect();
        let plan = metering_plan(&gateway, case, row.quota.clone(), &api, &key_ids).await;

        // Before anything is sent, the plan's own index is every key it meters.
        let mut metered = key_ids.clone();
        metered.sort();
        let idle = get_usage(&gateway, &plan, &date(from), &date(from), "").await;
        assert_eq!(
            idle.status, 200,
            "case {case:?}: expected 200 from the report, got {} with {:?}",
            idle.status, idle.body
        );
        assert_eq!(
            indexed_keys(&idle.body, case),
            metered,
            "case {case:?}: expected every metered key indexed before any request, got {:?}",
            idle.body["values"]
        );

        // Then what each key sends, which is what moves its own log and no other key's.
        for ((_, key_value), sent) in keys.iter().zip(row.sent) {
            for _ in 0..*sent {
                send_one(&gateway, &api, key_value, case).await;
            }
        }

        let through = plus(from, row.days - 1);
        let answer = get_usage(&gateway, &plan, &date(from), &date(through), "").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200 from the report, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            indexed_keys(&answer.body, case),
            metered,
            "case {case:?}: expected every metered key indexed, got {:?}",
            answer.body["values"]
        );
        for ((key_id, _), sent) in keys.iter().zip(row.sent) {
            let entries = log_of(&answer.body, key_id, case);
            let expected = expected_log(row, *sent);
            assert_eq!(
                entries, expected,
                "case {case:?}: expected {key_id} to report {expected:?} after sending {sent}, \
                 got {entries:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_index_follows_the_plans_associations_and_a_named_key_is_the_whole_report() {
    let case = "two metered keys, neither of which has sent anything";
    let gateway = Gateway::new();
    let api = metered_api(&gateway, "usage-index-associations").await;
    let day = date(today());
    let budget = 7;

    let (first, _) = api_key(&gateway, case, 400).await;
    let (second, _) = api_key(&gateway, case, 401).await;
    let (unmetered, _) = api_key(&gateway, case, 402).await;
    let plan = metering_plan(
        &gateway,
        case,
        Some(json!({ "limit": budget, "offset": 0, "period": "DAY" })),
        &api,
        &[first.clone(), second.clone()],
    )
    .await;

    // A key of the ACCOUNT that this plan does not meter is no part of this plan's index,
    // and naming it is refused rather than answered an empty report.
    let report = get_usage(&gateway, &plan, &day, &day, "").await;
    let mut metered = vec![first.clone(), second.clone()];
    metered.sort();
    assert_eq!(
        indexed_keys(&report.body, case),
        metered,
        "case {case:?}: expected the plan's own two keys, got {:?}",
        report.body["values"]
    );
    let refused = get_usage(&gateway, &plan, &day, &day, &format!("&keyId={unmetered}")).await;
    assert_failure(&refused, 404, "NotFoundException", case);

    // A `keyId` the plan DOES meter narrows the report to that key alone — including a key
    // that has sent nothing, whose log is the day of nothing sent against the whole budget.
    let narrowed = get_usage(&gateway, &plan, &day, &day, &format!("&keyId={second}")).await;
    assert_eq!(
        indexed_keys(&narrowed.body, case),
        vec![second.clone()],
        "case {case:?}: expected the named key alone, got {:?}",
        narrowed.body["values"]
    );
    assert_eq!(
        log_of(&narrowed.body, &second, case),
        vec![vec![0, budget]],
        "case {case:?}: expected the idle key's whole budget, got {:?}",
        narrowed.body["values"]
    );

    // And the index follows the ASSOCIATIONS: a key the plan stops metering leaves it, while
    // the key it still meters stays.
    let removed = gateway
        .call("DELETE", &format!("/usageplans/{plan}/keys/{first}"), None)
        .await;
    assert_eq!(
        removed.status, 202,
        "case {case:?}: expected the association to be removed, got {} with {:?}",
        removed.status, removed.body
    );
    let after = get_usage(&gateway, &plan, &day, &day, "").await;
    assert_eq!(
        indexed_keys(&after.body, case),
        vec![second.clone()],
        "case {case:?}: expected only the key the plan still meters, got {:?}",
        after.body["values"]
    );
}
