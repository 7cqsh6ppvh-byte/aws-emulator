// SPDX-License-Identifier: CC0-1.0

//! The `DeleteWarmPool` that asks for no force: which pools it takes, and what it answers for
//! a group that holds no pool at all.
//!
//! RULE under test: **the modelled `ResourceInUseFault` protects a warm pool only while that
//! pool HOLDS instances — the ones it prepared and has not given up — so a request carrying no
//! force takes any pool holding none, whatever left it empty (a pool that maintains nothing,
//! or one whose instances a later put took its size away from), answering HTTP 200 with an
//! empty result and leaving the group holding no pool; and a group that holds no pool holds
//! nothing the call addresses, so the call is refused HTTP 400 `ValidationError` with the one
//! sentence this service states for an absent pool, naming the group the REQUEST named —
//! however that request spells the force.**
//!
//! Why it matters: taking a warm pool down without the force is the ordinary teardown, and the
//! one the documented sequence ends in — the pool's size is taken to nothing, its instances go,
//! and the pool is then removed. A refusal that fired for a pool holding nothing would make that
//! sequence impossible to finish and would stop telling a client that its warmed instances are
//! at stake; and a delete that answered 200 for a group with no pool would hide a wrong group
//! name and a double delete from every client that checks.
//!
//! The rows differ along what the rule generalises over: HOW a pool came to hold no instance
//! (it maintains none, its group is already at its maximum, or a later put took its size away
//! from the instances it had held), the group name the absent-pool sentence has to carry (its
//! shortest and longest shapes), whether the group ever held a pool, and how the request spells
//! the force it is refused regardless of.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;

use crate::support::{
    borrowed, element_body, emulator, p, query, tag_value, tag_values, xml_unescape,
};

/// How often a poll re-reads a warm pool.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a poll keeps trying before it gives up: the span this service owes the preparation
/// of an instance plus the one it owes that instance's own transition afterwards, with ample
/// margin for a loaded machine — derived from the service's own span, so the two cannot drift
/// apart.
fn poll_budget() -> Duration {
    autoscaling::state::LIFECYCLE_TRANSITION * 3 + Duration::from_secs(10)
}

/// The zone the groups of this suite place their instances in, in the Region the harness signs
/// for.
const ZONE: &str = "us-west-2a";

/// The launch template the harness seeds for this crate's groups.
const LAUNCH_TEMPLATE: &str = "lt-1";

/// The `PoolState` every pool of this suite is put in, one of the model's own `WarmPoolState`
/// values (`smithy_query(query="shape",shape="WarmPoolState")`).
const POOL_STATE: &str = "Stopped";

/// Every spelling of the force this suite sends: the member left out of the request, the force
/// explicitly declined, and the force explicitly asked for — an absent pool is refused the same
/// way for all three, because there is no pool for the force to act on.
const FORCE_SPELLINGS: &[(&str, Option<&str>)] = &[
    ("the member left out", None),
    ("the force declined", Some("false")),
    ("the force asked for", Some("true")),
];

/// The whole sentence a call addressed at the warm pool of a group that holds none is refused
/// with: fixed text apart from the group the request named.
///
/// Written out here rather than taken from the service's own builder — a test that re-used the
/// implementation's literal would assert nothing.
fn absent_warm_pool_message(group: &str) -> String {
    format!("No warm pool found for Auto Scaling group '{group}'.")
}

/// The longest name a group may carry, and so the longest the absent-pool sentence has to
/// carry: `AutoScalingGroupName` targets `XmlStringMaxLen255` (len 1..255,
/// `smithy_query(query="shape",shape="XmlStringMaxLen255")`).
const MAX_GROUP_NAME_LENGTH: usize = 255;

/// Create one group placed by Availability Zone alone, with the bounds a case needs.
async fn create_group(router: &MultiServiceRouter, name: &str, max_size: i32, desired: i32) {
    let params = vec![
        p("AutoScalingGroupName", name),
        p("LaunchTemplate.LaunchTemplateName", LAUNCH_TEMPLATE),
        p("MinSize", "0"),
        p("MaxSize", max_size.to_string()),
        p("DesiredCapacity", desired.to_string()),
        p("AvailabilityZones.member.1", ZONE),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "creating {name:?}: expected 200, got {status} with {body}"
    );
}

/// Configure `group`'s warm pool: its own minimum, and the prepared capacity a case names
/// (`None` leaves the pool's size to the group's own maximum, as the model documents).
async fn put_warm_pool(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
    min_size: i32,
    prepared_capacity: Option<i32>,
) {
    let mut params = vec![
        p("AutoScalingGroupName", group),
        p("MinSize", min_size.to_string()),
        p("PoolState", POOL_STATE),
    ];
    if let Some(prepared) = prepared_capacity {
        params.push(p("MaxGroupPreparedCapacity", prepared.to_string()));
    }
    let (status, body) = query(router, "PutWarmPool", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutWarmPool({group}) expected 200, got {status} with {body}"
    );
}

/// The warm pool of `group` as the service reports it now: whether it reports a pool at all,
/// and the instance ids it reports beside it.
async fn describe_pool(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
) -> (bool, Vec<String>) {
    let (status, body) = query(
        router,
        "DescribeWarmPool",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeWarmPool({group}) expected 200, got {status} with {body}"
    );
    (
        !tag_value(&body, "WarmPoolConfiguration").is_empty(),
        tag_values(&body, "InstanceId"),
    )
}

/// Read `group`'s warm pool until it reports `wanted` instances, or a generous deadline passes
/// — the CONDITION, never a fixed wait.
async fn pool_holding(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
    wanted: usize,
) -> Vec<String> {
    let deadline = Instant::now() + poll_budget();
    loop {
        let (_, instances) = describe_pool(case, router, group).await;
        if instances.len() == wanted || Instant::now() >= deadline {
            return instances;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `DeleteWarmPool` for `group`, spelling `ForceDelete` as `force` (or leaving the member out
/// of the request when it is `None`).
async fn delete_warm_pool(
    router: &MultiServiceRouter,
    group: &str,
    force: Option<&str>,
) -> (u16, String) {
    let mut params = vec![p("AutoScalingGroupName", group)];
    if let Some(force) = force {
        params.push(p("ForceDelete", force));
    }
    query(router, "DeleteWarmPool", &borrowed(&params)).await
}

/// One row of the empty-pool table: the group's bounds, the pool it is first given, and how
/// many instances that pool maintains before the row empties it.
struct Row {
    case: &'static str,
    group: &'static str,
    max_size: i32,
    desired: i32,
    min_size: i32,
    /// `None` leaves the pool's size to the group's maximum, as the model documents.
    prepared_capacity: Option<i32>,
    /// How many instances the pool this row starts with maintains.
    maintained: usize,
}

/// RULE: the unforced delete takes every pool that holds no instance, whatever left it empty —
/// and the pool that still HOLDS instances is the only one it refuses, so emptying a pool is
/// what makes that same request succeed.
#[tokio::test]
async fn an_unforced_delete_takes_every_pool_that_holds_no_instance() {
    let (router, _engine) = emulator();

    // The rows differ in how the pool comes to hold nothing: one that maintains nothing of its
    // own, one whose group leaves it no difference to maintain, and one that HELD instances
    // until a later put took its size away from them.
    let rows = [
        Row {
            case: "a pool whose own prepared capacity maintains nothing",
            group: "asg-unforced-maintains-none",
            max_size: 2,
            desired: 0,
            min_size: 0,
            prepared_capacity: Some(0),
            maintained: 0,
        },
        Row {
            case: "a pool whose group is already at its own maximum",
            group: "asg-unforced-at-maximum",
            max_size: 1,
            desired: 1,
            min_size: 0,
            prepared_capacity: None,
            maintained: 0,
        },
        Row {
            case: "a pool a later put took the size away from",
            group: "asg-unforced-emptied",
            max_size: 2,
            desired: 0,
            min_size: 2,
            prepared_capacity: Some(2),
            maintained: 2,
        },
    ];

    // Every row's pool is configured FIRST, and the WITNESS last: a second group whose pool
    // maintains one instance, so this suite learns from the service's own report — rather than
    // from a clock of its own — that the preparation every earlier put owed has come due. A
    // pool that maintains nothing has then had its chance to prepare something and has not.
    for row in &rows {
        create_group(&router, row.group, row.max_size, row.desired).await;
        put_warm_pool(
            row.case,
            &router,
            row.group,
            row.min_size,
            row.prepared_capacity,
        )
        .await;
    }
    let witness = "asg-unforced-witness";
    create_group(&router, witness, 1, 0).await;
    put_warm_pool("the witness", &router, witness, 1, Some(1)).await;
    let warmed = pool_holding("the witness", &router, witness, 1).await;
    assert_eq!(
        warmed.len(),
        1,
        "the witness pool must have prepared its instance, got {warmed:?}"
    );

    for row in &rows {
        let case = row.case;
        // What the pool maintains is what it holds by now — nothing, for the rows that
        // maintain nothing.
        let held = pool_holding(case, &router, row.group, row.maintained).await;
        assert_eq!(
            held.len(),
            row.maintained,
            "case {case:?}: expected the pool to hold {} instance(s), got {held:?}",
            row.maintained
        );

        if !held.is_empty() {
            // While it HOLDS them, the unforced delete is the refusal the model publishes for
            // it, and the pool survives whole: this is the one state the refusal belongs to.
            let (status, body) = delete_warm_pool(&router, row.group, None).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the delete of a pool holding {held:?} to be refused, \
                 got {status} with {body}"
            );
            assert_eq!(
                (
                    tag_value(&body, "Code"),
                    xml_unescape(&tag_value(&body, "Message"))
                ),
                (
                    "ResourceInUse".to_string(),
                    autoscaling::state::WARM_POOL_IN_USE_MESSAGE.to_string()
                ),
                "case {case:?}: unexpected refusal of a pool holding instances, got {body}"
            );
            let (reported, instances) = describe_pool(case, &router, row.group).await;
            assert!(
                reported && instances == held,
                "case {case:?}: expected the pool and {held:?} to survive the refusal, got \
                 reported={reported} with {instances:?}"
            );

            // Taking the pool's size to nothing is what empties it: the instances it held go,
            // and the pool is then one that holds none.
            put_warm_pool(case, &router, row.group, 0, Some(0)).await;
            let left = pool_holding(case, &router, row.group, 0).await;
            assert!(
                left.is_empty(),
                "case {case:?}: expected the emptied pool to hold no instance, got {left:?}"
            );
        }

        // The pool holds nothing, so the request that asks for no force takes it — with the
        // empty result the operation's output shape carries no member for.
        let (status, body) = delete_warm_pool(&router, row.group, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the unforced delete to be accepted, got {status} with {body}"
        );
        assert!(
            body.contains("DeleteWarmPoolResult")
                && element_body(&body, "DeleteWarmPoolResult")
                    .unwrap_or_default()
                    .trim()
                    .is_empty(),
            "case {case:?}: expected an empty DeleteWarmPoolResult, got {body}"
        );
        // ...and the group that outlived its pool reports none, instances included.
        let (reported, instances) = describe_pool(case, &router, row.group).await;
        assert_eq!(
            (reported, instances),
            (false, Vec::new()),
            "case {case:?}: expected the group to report no pool and no warmed instance"
        );
    }

    // Nothing the suite did to the rows touched the witness: its pool and its instance are
    // where they were, so each delete above addressed the group it named.
    let (reported, instances) = describe_pool("the witness", &router, witness).await;
    assert_eq!(
        (reported, instances),
        (true, warmed),
        "expected the witness pool to be untouched by the deletes beside it"
    );
}

/// RULE: a group that holds no warm pool is refused the delete — with the absent-pool sentence
/// naming the group the request named — whether the group never had a pool or had one this
/// caller just took, and however the request spells the force.
#[tokio::test]
async fn a_delete_addressed_at_a_group_holding_no_pool_names_that_group() {
    let (router, _engine) = emulator();

    // The group names differ along the shape the sentence's one variable part takes: a short
    // name, one carrying the punctuation a name may hold, and the longest name a group may be
    // created under.
    let longest = format!(
        "asg-unforced-{}",
        "x".repeat(MAX_GROUP_NAME_LENGTH - "asg-unforced-".len())
    );
    assert_eq!(
        longest.len(),
        MAX_GROUP_NAME_LENGTH,
        "the longest name of this table must be the longest a group may carry, got {}",
        longest.len()
    );
    let names = [
        ("a short name", "a".to_string()),
        (
            "a name carrying punctuation",
            "asg.unforced_delete-2".to_string(),
        ),
        ("the longest name a group may carry", longest),
    ];

    for (row, (shape, name)) in names.iter().enumerate() {
        create_group(&router, name, 1, 0).await;
        // HOW the group came to hold no pool: one that never had a pool at all, and one whose
        // pool this caller took with the unforced delete. The second group carries a name of
        // this suite's own, so the longest name above stays the longest one a group may carry.
        let had_one = format!("asg-unforced-had-one-{row}");
        create_group(&router, &had_one, 1, 0).await;
        let taken = format!("{shape}: a pool this caller took");
        put_warm_pool(&taken, &router, &had_one, 0, Some(0)).await;
        let (status, body) = delete_warm_pool(&router, &had_one, None).await;
        assert_eq!(
            status, 200,
            "case {taken:?}: expected the unforced delete to be accepted, got {status} with \
             {body}"
        );

        for (history, group) in [
            (format!("{shape}: a group that never had a pool"), name),
            (taken.clone(), &had_one),
        ] {
            for (spelling, force) in FORCE_SPELLINGS {
                let case = format!("{history}, deleted with {spelling}");
                let (status, body) = delete_warm_pool(&router, group, *force).await;
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected the delete to be refused, got {status} with {body}"
                );
                assert_eq!(
                    (
                        tag_value(&body, "Code"),
                        xml_unescape(&tag_value(&body, "Message"))
                    ),
                    (
                        "ValidationError".to_string(),
                        absent_warm_pool_message(group)
                    ),
                    "case {case:?}: unexpected refusal, got {body}"
                );
                // The refusal moved nothing: the group still holds no pool, and still answers
                // the read.
                let (reported, instances) = describe_pool(&case, &router, group).await;
                assert_eq!(
                    (reported, instances),
                    (false, Vec::new()),
                    "case {case:?}: expected the group to still report no pool"
                );
            }
        }
    }
}
