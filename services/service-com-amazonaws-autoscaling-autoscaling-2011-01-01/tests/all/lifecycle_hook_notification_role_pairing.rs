// SPDX-License-Identifier: CC0-1.0

//! The notification PAIR of a lifecycle hook, over the awsQuery wire: a hook may not be
//! stored carrying a notification target it would have to PUBLISH to without the role that
//! publishes to it.
//!
//! The RULE under test, in one sentence: a hook's `NotificationTargetARN` and its `RoleARN` are
//! ONE configuration — the role is "the ARN of the IAM role that allows the Auto Scaling group to
//! publish to the specified notification target"
//! (`smithy_query(query="doc",shape="PutLifecycleHookType",member="RoleARN")`) — so a write that
//! would leave the hook standing with such a target and no role is refused with HTTP 400
//! `ValidationError` and stores nothing, while the identical write with a role standing is
//! served and read back off the group. The role is "required for new lifecycle hooks, but
//! optional when updating existing hooks" (same member), so the role that STANDS is the one the
//! request carries where it carries one and the stored hook's otherwise. The one target that
//! needs none is the one this service does not publish to at all — the role is "valid only if the
//! notification target is an Amazon SNS topic or an Amazon SQS queue" (same member) — which is
//! the target it notifies by INVOKING it.
//!
//! The tables span what that rule generalises over: which vendor the target names (each vendor
//! the service would publish to, a resource field carrying further characters, another partition,
//! and a value naming no vendor at all), which WRITER carried it (the upsert or the hook
//! specifications of a group create), whether the write CREATES or UPDATES the hook, where the
//! standing role comes from (the request, the stored hook, nowhere), and the writes that need no
//! role at all (no standing target, the empty value, a role alone, and the one target this
//! service notifies by INVOKING it, which `lifecycle_hook_lambda_notification_target.rs` pins end
//! to end). Every row reads the group's hooks back through `DescribeLifecycleHooks`, so no row
//! can pass on a refusal that stored something anyway — or on an accepted call that stored
//! nothing.
//!
//! `lifecycle_hooks.rs` owns the hook harness; it is driven from here rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::lifecycle_hooks::{
    create_group, described_hook, described_hooks, put_hook, role_arn, RESULTS, TRANSITIONS,
};
use crate::support::{
    borrowed, group_exists, new_engine, p, query, router_with, tag_value, xml_unescape, REGION,
};

/// The whole message a write that would leave a hook standing with a notification target and
/// no role is refused with: fixed text naming the two members, with no part of the request in
/// it.
///
/// Spelled out here rather than taken from the crate, so the assertion does not take the
/// handler's own word for the sentence.
const ROLE_REQUIRED: &str =
    "'RoleARN' parameter required when 'NotificationTargetARN' parameter is specified";

/// The targets the pairing rule is about: every value a hook may stand with that this service
/// would have to PUBLISH to — each vendor it publishes a notification to, and a value that names
/// no vendor at all — none of which can be notified without the role that publishes to it. A
/// target of a vendor this service notifies no target of is refused on its vendor instead
/// (`lifecycle_hook_and_notification_refusals.rs`), and the one target that stands with no role is
/// pinned in `lifecycle_hook_lambda_notification_target.rs`.
fn role_bearing_targets() -> Vec<(&'static str, String)> {
    let account = ::engine::emulator_account_id();
    vec![
        (
            "an Amazon SNS topic",
            format!("arn:aws:sns:{REGION}:{account}:asg-pair-topic"),
        ),
        (
            "an Amazon SQS queue",
            format!("arn:aws:sqs:{REGION}:{account}:asg-pair-queue"),
        ),
        (
            "a queue whose name carries the characters a name may carry",
            format!("arn:aws:sqs:{REGION}:{account}:asg-pair-queue_2.fifo"),
        ),
        (
            "a topic of another partition",
            format!("arn:aws-us-gov:sns:us-gov-west-1:{account}:asg-pair-topic"),
        ),
        (
            "a value that carries no ARN fields at all, so it names no vendor",
            "asg-pair-topic".to_string(),
        ),
    ]
}

/// Which writer of a group's hook collection carried the members.
#[derive(Debug, Clone, Copy)]
enum Writer {
    /// `PutLifecycleHook`, which CREATES the hook here.
    Upsert,
    /// `CreateAutoScalingGroup`, carrying the hook in its own
    /// `LifecycleHookSpecificationList`.
    GroupCreateSpecification,
}

/// Write the hook `hook` of `group` through `writer`, carrying `members` beyond the two names
/// and the transition, and answer the status, wire error code and message.
///
/// The group is created first for the upsert, since a hook is a named child of a group; the
/// specification path creates the group and the hook in ONE call, which is what makes it a
/// second writer of the same collection.
async fn write_hook(
    router: &MultiServiceRouter,
    writer: Writer,
    group: &str,
    hook: &str,
    members: &[(String, String)],
) -> (u16, String, String) {
    match writer {
        Writer::Upsert => {
            create_group(router, group).await;
            let mut all = vec![p("LifecycleTransition", TRANSITIONS[0])];
            all.extend_from_slice(members);
            put_hook(router, group, hook, &all).await
        }
        Writer::GroupCreateSpecification => {
            create_group_with_hook(router, group, hook, members).await
        }
    }
}

/// Post one `CreateAutoScalingGroup` for an empty group whose `LifecycleHookSpecificationList`
/// carries `hook` with `members` beyond its name and transition, and answer its status, wire
/// error code and message.
async fn create_group_with_hook(
    router: &MultiServiceRouter,
    group: &str,
    hook: &str,
    members: &[(String, String)],
) -> (u16, String, String) {
    let mut params = vec![
        p("AutoScalingGroupName", group),
        p("LaunchTemplate.LaunchTemplateName", "lt-1"),
        p("MinSize", "0"),
        p("MaxSize", "1"),
        p("DesiredCapacity", "0"),
        p("AvailabilityZones.member.1", format!("{REGION}a")),
        p(
            "LifecycleHookSpecificationList.member.1.LifecycleHookName",
            hook,
        ),
        p(
            "LifecycleHookSpecificationList.member.1.LifecycleTransition",
            TRANSITIONS[0],
        ),
    ];
    params.extend(members.iter().map(|(member, value)| {
        p(
            format!("LifecycleHookSpecificationList.member.1.{member}").as_str(),
            value.clone(),
        )
    }));
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    (
        status,
        tag_value(&body, "Code"),
        xml_unescape(&tag_value(&body, "Message")),
    )
}

/// RULE: a target the hook would have to publish to, with no role standing, is refused with the
/// pairing sentence and stores nothing, whichever value it is and whichever writer carried it —
/// and the identical write with a role is served and reports both members back.
#[tokio::test]
async fn a_notification_target_with_no_role_is_refused_and_stores_nothing() {
    for writer in [Writer::Upsert, Writer::GroupCreateSpecification] {
        for (index, (target_case, target)) in role_bearing_targets().into_iter().enumerate() {
            let case = format!("{writer:?} / {target_case}");
            let hook = "hook-pair";

            // Without the role: refused, and neither the hook nor — for the writer that
            // would have created it — the group itself is stored.
            let router = router_with(new_engine());
            let group = format!("asg-pair-{index}");
            let (status, code, message) = write_hook(
                &router,
                writer,
                &group,
                hook,
                &[p("NotificationTargetARN", target.clone())],
            )
            .await;
            assert_eq!(
                (status, code.as_str()),
                (400, "ValidationError"),
                "case {case:?}: expected a 400 ValidationError, got {status} {code:?}: \
                 {message:?}"
            );
            assert_eq!(
                message, ROLE_REQUIRED,
                "case {case:?}: expected the pairing sentence, got {message:?}"
            );
            let held = described_hooks(&router, &group, &[]).await;
            assert!(
                held.is_empty(),
                "case {case:?}: a refused write stores no hook, got {held:?}"
            );
            if matches!(writer, Writer::GroupCreateSpecification) {
                assert!(
                    !group_exists(&router, &group).await,
                    "case {case:?}: a refused create stores no group either"
                );
            }

            // With the role: the same write is served, and the group reports the pair.
            let router = router_with(new_engine());
            let (status, code, message) = write_hook(
                &router,
                writer,
                &group,
                hook,
                &[
                    p("NotificationTargetARN", target.clone()),
                    p("RoleARN", role_arn("paired")),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the paired write must be served, got {status} {code:?}: \
                 {message:?}"
            );
            let stored = described_hook(&router, &group, hook).await;
            assert_eq!(
                (
                    stored.notification_target_arn.as_str(),
                    stored.role_arn.as_str()
                ),
                (target.as_str(), role_arn("paired").as_str()),
                "case {case:?}: the stored hook must carry the pair the write named, got \
                 {stored:?}"
            );
        }
    }
}

/// RULE: the role that stands is the request's where it carries one and the STORED hook's
/// otherwise, so an update that names only a target is served on a hook that already carries
/// a role and refused on one that carries none — and a refused update leaves every member of
/// the stored hook as it was.
#[tokio::test]
async fn the_standing_role_may_come_from_the_stored_hook() {
    let router = router_with(new_engine());
    let group = "asg-pair-standing";
    create_group(&router, group).await;

    // A hook created WITH the pair: an update that names only another target stands with the
    // role the hook carries, so it is served.
    let paired = "hook-paired";
    let first = format!("arn:aws:sns:{REGION}:{}:asg-pair-first", ::engine::emulator_account_id());
    let second = format!(
        "arn:aws:sns:{REGION}:{}:asg-pair-second",
        ::engine::emulator_account_id()
    );
    let (status, code, message) = put_hook(
        &router,
        group,
        paired,
        &[
            p("LifecycleTransition", TRANSITIONS[0]),
            p("NotificationTargetARN", first.clone()),
            p("RoleARN", role_arn("standing")),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the create of the paired hook must be served, got {status} {code:?}: {message:?}"
    );
    let (status, code, message) = put_hook(
        &router,
        group,
        paired,
        &[p("NotificationTargetARN", second.clone())],
    )
    .await;
    assert_eq!(
        status, 200,
        "an update naming only a target must stand with the stored role, got {status} \
         {code:?}: {message:?}"
    );
    let stored = described_hook(&router, group, paired).await;
    assert_eq!(
        (
            stored.notification_target_arn.as_str(),
            stored.role_arn.as_str()
        ),
        (second.as_str(), role_arn("standing").as_str()),
        "the update must store the target it named under the stored role, got {stored:?}"
    );

    // A hook created with NEITHER half of the pair: an update that names only a target has no
    // role to stand with, so it is refused and the hook is untouched.
    let bare = "hook-bare";
    let (status, code, message) = put_hook(
        &router,
        group,
        bare,
        &[
            p("LifecycleTransition", TRANSITIONS[1]),
            p("HeartbeatTimeout", "300"),
            p("DefaultResult", RESULTS[0]),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the create of the bare hook must be served, got {status} {code:?}: {message:?}"
    );
    let before = described_hook(&router, group, bare).await;
    let (status, code, message) =
        put_hook(&router, group, bare, &[p("NotificationTargetARN", first.clone())]).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationError"),
        "an update with no role standing must be refused, got {status} {code:?}: {message:?}"
    );
    assert_eq!(
        message, ROLE_REQUIRED,
        "expected the pairing sentence for the update, got {message:?}"
    );
    let after = described_hook(&router, group, bare).await;
    assert_eq!(
        after, before,
        "a refused update must leave the stored hook exactly as it was, got {after:?}"
    );

    // And the role on its own makes the same target admissible: with it in the request the
    // update is served.
    let (status, code, message) = put_hook(
        &router,
        group,
        bare,
        &[
            p("NotificationTargetARN", first.clone()),
            p("RoleARN", role_arn("late")),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the update that carries the role must be served, got {status} {code:?}: {message:?}"
    );
    let after = described_hook(&router, group, bare).await;
    assert_eq!(
        (
            after.notification_target_arn.as_str(),
            after.role_arn.as_str()
        ),
        (first.as_str(), role_arn("late").as_str()),
        "the paired update must store both members, got {after:?}"
    );
}

/// RULE: the rule is about the target the hook would have to publish to, so a write that leaves
/// it standing with no such target needs no role at all — no target member, the empty value that
/// clears a stored target, a role named on its own, and the target this service notifies by
/// invoking it are each served.
#[tokio::test]
async fn a_write_that_leaves_no_target_to_publish_to_needs_no_role() {
    let account = ::engine::emulator_account_id();
    // (case, the members the write carries beyond the names and the transition)
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        ("no target member at all", Vec::new()),
        (
            "the empty value, which names no target",
            vec![p("NotificationTargetARN", "")],
        ),
        (
            "the empty value beside the other members",
            vec![
                p("NotificationTargetARN", ""),
                p("NotificationMetadata", "drain"),
                p("HeartbeatTimeout", "300"),
            ],
        ),
        (
            "a role on its own, which names no target to publish to",
            vec![p("RoleARN", role_arn("alone"))],
        ),
    ];

    for (index, (case, members)) in rows.iter().enumerate() {
        let router = router_with(new_engine());
        let group = format!("asg-pair-none-{index}");
        create_group(&router, &group).await;
        let hook = "hook-no-target";
        let mut all = vec![p("LifecycleTransition", TRANSITIONS[0])];
        all.extend_from_slice(members);
        let (status, code, message) = put_hook(&router, &group, hook, &all).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {code:?}: {message:?}"
        );
        let stored = described_hook(&router, &group, hook).await;
        let named = |member: &str| {
            members
                .iter()
                .find(|(key, _)| key == member)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        assert_eq!(
            (
                stored.notification_target_arn.as_str(),
                stored.role_arn.as_str()
            ),
            (
                named("NotificationTargetARN").as_str(),
                named("RoleARN").as_str()
            ),
            "case {case:?}: the hook must hold exactly the pair the write named, got {stored:?}"
        );
    }

    // A function is the target this service notifies WITHOUT a role: no AWS Lambda is mounted
    // beside this suite, so nothing answers about the function's own policy and the write is
    // served with no role — what the grant on such a target decides is pinned end to end in
    // `lifecycle_hook_lambda_notification_target.rs`.
    let router = router_with(new_engine());
    let group = "asg-pair-function";
    create_group(&router, group).await;
    let function = format!("arn:aws:lambda:{REGION}:{account}:function:asg-pair-fn:7");
    let (status, code, message) = put_hook(
        &router,
        group,
        "hook-function",
        &[
            p("LifecycleTransition", TRANSITIONS[0]),
            p("NotificationTargetARN", function.clone()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "a function target needs no role, got {status} {code:?}: {message:?}"
    );
    let stored = described_hook(&router, group, "hook-function").await;
    assert_eq!(
        (
            stored.notification_target_arn.as_str(),
            stored.role_arn.as_str()
        ),
        (function.as_str(), ""),
        "the stored hook must carry the function and no role, got {stored:?}"
    );

    // The same holds for a hook that HELD a pair: clearing the target needs no role named
    // again, and the cleared hook can then be updated without one.
    let router = router_with(new_engine());
    let group = "asg-pair-cleared";
    create_group(&router, group).await;
    let hook = "hook-cleared-pair";
    let target = format!(
        "arn:aws:sqs:{REGION}:{}:asg-pair-cleared-q",
        ::engine::emulator_account_id()
    );
    let (status, code, message) = put_hook(
        &router,
        group,
        hook,
        &[
            p("LifecycleTransition", TRANSITIONS[0]),
            p("NotificationTargetARN", target),
            p("RoleARN", role_arn("cleared")),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the paired create must be served, got {status} {code:?}: {message:?}"
    );
    for (case, members) in [
        ("the clearing call", vec![p("NotificationTargetARN", "")]),
        ("a later narrow update", vec![p("HeartbeatTimeout", "600")]),
    ] {
        let (status, code, message) = put_hook(&router, group, hook, &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {code:?}: {message:?}"
        );
        let stored = described_hook(&router, group, hook).await;
        assert_eq!(
            stored.notification_target_arn,
            String::new(),
            "case {case:?}: the hook must hold no target, got {stored:?}"
        );
    }
}

/// RULE: the pairing rule is one of the rules about the values a request carries, and the
/// value rules are checked in the order they are published — so a target of a vendor the
/// service cannot notify is refused on its VENDOR even when no role is named, which is the
/// sentence that tells the caller what to correct first.
#[tokio::test]
async fn an_unsupported_vendor_is_refused_on_its_vendor_before_the_pairing_rule() {
    let router = router_with(new_engine());
    let group = "asg-pair-precedence";
    create_group(&router, group).await;

    let (status, code, message) = put_hook(
        &router,
        group,
        "hook-precedence",
        &[
            p("LifecycleTransition", TRANSITIONS[0]),
            p("NotificationTargetARN", "arn:aws:s3:::asg-pair-bucket"),
        ],
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationError"),
        "expected a 400 ValidationError, got {status} {code:?}: {message:?}"
    );
    assert!(
        message.contains("'NotificationTargetARN' is invalid") && message.contains("'s3'"),
        "expected the vendor sentence for the unsupported target, got {message:?}"
    );
    let held = described_hooks(&router, group, &[]).await;
    assert!(
        held.is_empty(),
        "a refused write stores no hook, got {held:?}"
    );
}
