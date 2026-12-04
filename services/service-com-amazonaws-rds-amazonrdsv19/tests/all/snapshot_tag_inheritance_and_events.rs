// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a MANUAL DB SNAPSHOT of a DB instance inherits and records.
//!
//! Two rules are under test.
//!
//! * `CopyTagsToSnapshot` — "specifies whether to copy tags from the DB instance to snapshots
//!   of the DB instance … By default, tags aren't copied"
//!   (`smithy_query(query="doc",shape="DBInstance",member="CopyTagsToSnapshot")`) — so a
//!   snapshot taken of an instance carries that instance's tags exactly when the instance has
//!   the setting on, with the tags the request itself names on top of them: a key the request
//!   names keeps the value the request gave it. It holds for the snapshots a caller asks for
//!   and the ones this service takes itself.
//! * A manual snapshot records the published creation events at BOTH ends of the change: the
//!   start when the snapshot is accepted and the completion once it reaches `available`
//!   (`DescribeEvents` with `SourceType` `db-snapshot`, `Event$Message` "Creating manual
//!   snapshot" then "Manual snapshot created", each in the `creation` category and under the
//!   snapshot's own identifier and ARN). A consumer that waits for the completion before
//!   copying or exporting the snapshot has nothing to wait for otherwise.
//!
//! The rows span what each rule generalises over: for the tags, both values of the setting
//! plus the documented default of omitting it, and whether the request names tags of its own,
//! none, or one whose key the instance already carries; for the events, the ways a manual
//! snapshot comes to exist (a `CreateDBSnapshot` and the final snapshot a `DeleteDBInstance`
//! takes). Each snapshot's tags are read back through BOTH readers of them —
//! `DescribeDBSnapshots` and `ListTagsForResource` on the snapshot's own ARN — so a snapshot
//! whose tags only one report knew about could not pass.
//!
//! Every call goes over the wire through the one mounting helper this test target has, and
//! every assertion reads the XML the emulator answered with. Nothing here waits on the clock:
//! a transition this service owes is waited out by polling a REPORTING call through
//! `crate::lifecycle_poll_loops::poll_until`, so what ends a wait is the CONDITION.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_ok, optional_text, subtrees, text, texts, the_instance, REGION,
};
use crate::lifecycle_poll_loops::{poll_until, read_instance};

/// The engine every instance below runs, and the class it runs on: the subject here is what a
/// snapshot inherits and records, which neither of them changes.
const ENGINE: &str = "mysql";
const CLASS: &str = "db.t3.micro";

/// The account id every generated emulator presents, which the snapshot ARNs below are read
/// against.
const ACCOUNT: &str = "000000000000";

/// The status a DB snapshot reports once the clock has made it due.
const AVAILABLE: &str = "available";

/// `Event$Message` of the published row recorded when a manual snapshot STARTS.
const CREATING: &str = "Creating manual snapshot";

/// `Event$Message` of the published row recorded once that snapshot has been TAKEN.
const CREATED: &str = "Manual snapshot created";

/// `arn:aws:rds:<region>:<account>:snapshot:<identifier>`, the ARN a DB snapshot of this
/// emulator publishes and the only thing a tag read can address it by.
fn snapshot_arn(identifier: &str) -> String {
    format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{identifier}")
}

/// Create an instance with `extra` and poll a REPORTING call until it reports `available`,
/// which is the state a snapshot of it is accepted in.
async fn available_instance(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    extra: &[(String, String)],
) {
    let mut params: Vec<(String, String)> = vec![
        ("DBInstanceIdentifier".to_string(), identifier.to_string()),
        ("Engine".to_string(), ENGINE.to_string()),
        ("DBInstanceClass".to_string(), CLASS.to_string()),
    ];
    params.extend(extra.iter().cloned());
    expect_ok(case, call(router, "CreateDBInstance", &params).await);
    poll_until(
        case,
        &format!("{identifier} reaching available"),
        || read_instance(router, identifier),
        |status, body| {
            status == 200 && text(&the_instance(case, body), "DBInstanceStatus") == "available"
        },
    )
    .await;
}

/// `DescribeDBSnapshots` for one snapshot, as the HTTP status and the body — the reporting
/// call a poll loop drives.
async fn read_snapshot(
    router: &MultiServiceRouter,
    identifier: &str,
) -> (u16, String) {
    call(
        router,
        "DescribeDBSnapshots",
        &[("DBSnapshotIdentifier", identifier)],
    )
    .await
}

/// Poll `DescribeDBSnapshots` until the snapshot reports `available`, answering the body.
async fn reach_available_snapshot(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    let (body, _polls) = poll_until(
        case,
        &format!("snapshot {identifier} reaching {AVAILABLE}"),
        || read_snapshot(router, identifier),
        |status, body| {
            status == 200 && optional_text(body, "Status").as_deref() == Some(AVAILABLE)
        },
    )
    .await;
    body
}

/// The `(Key, Value)` of every `<Tag>` in `xml`, in document order.
fn reported_tags(xml: &str) -> Vec<(String, String)> {
    subtrees(xml, "Tag")
        .iter()
        .map(|tag| {
            (
                texts(tag, "Key").first().cloned().unwrap_or_default(),
                texts(tag, "Value").first().cloned().unwrap_or_default(),
            )
        })
        .collect()
}

/// The tags `ListTagsForResource` reports for `resource_name`.
async fn list_tags(
    router: &MultiServiceRouter,
    case: &str,
    resource_name: &str,
) -> Vec<(String, String)> {
    let body = expect_ok(
        case,
        call(
            router,
            "ListTagsForResource",
            &[("ResourceName", resource_name)],
        )
        .await,
    );
    reported_tags(&body)
}

/// `[(key, value), ..]` as the reports carry them.
fn owned(tags: &[(&str, &str)]) -> Vec<(String, String)> {
    tags.iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// One row of the tag-copying table.
struct TagRow {
    case: &'static str,
    identifier: &'static str,
    /// `CopyTagsToSnapshot` as the create names it, or `None` for a create that omits it and
    /// so takes the documented default.
    copy_tags: Option<&'static str>,
    /// The tags the INSTANCE carries.
    instance_tags: &'static [(&'static str, &'static str)],
    /// The tags the `CreateDBSnapshot` request names.
    requested_tags: &'static [(&'static str, &'static str)],
    /// The tags the snapshot must carry, in the order both readers report them.
    expected: &'static [(&'static str, &'static str)],
}

/// `Tags.Tag.<n>.Key` / `.Value` for a list of tags.
fn tag_params(tags: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut params = Vec::new();
    for (index, (key, value)) in tags.iter().enumerate() {
        let position = index + 1;
        params.push((format!("Tags.Tag.{position}.Key"), (*key).to_string()));
        params.push((format!("Tags.Tag.{position}.Value"), (*value).to_string()));
    }
    params
}

/// RULE: a snapshot taken of an instance carries the instance's tags exactly when the
/// instance asks for them to be copied, with the request's own tags on top.
#[tokio::test]
async fn a_manual_snapshot_carries_the_instances_tags_only_when_the_instance_asks_for_it() {
    let router = emulator();

    let rows: &[TagRow] = &[
        TagRow {
            case: "the instance copies its tags and the request adds one",
            identifier: "emu-snaptags-copied",
            copy_tags: Some("true"),
            instance_tags: &[("cost-centre", "c-42")],
            requested_tags: &[("taken-by", "the-test")],
            expected: &[("cost-centre", "c-42"), ("taken-by", "the-test")],
        },
        TagRow {
            case: "the instance does not copy its tags",
            identifier: "emu-snaptags-kept",
            copy_tags: Some("false"),
            instance_tags: &[("cost-centre", "c-42")],
            requested_tags: &[("taken-by", "the-test")],
            expected: &[("taken-by", "the-test")],
        },
        TagRow {
            case: "the create omits the setting, so tags are not copied",
            identifier: "emu-snaptags-default",
            copy_tags: None,
            instance_tags: &[("cost-centre", "c-42")],
            requested_tags: &[("taken-by", "the-test")],
            expected: &[("taken-by", "the-test")],
        },
        TagRow {
            case: "the instance copies its tags and the request names none",
            identifier: "emu-snaptags-inherit",
            copy_tags: Some("true"),
            instance_tags: &[("cost-centre", "c-42"), ("owner", "platform")],
            requested_tags: &[],
            expected: &[("cost-centre", "c-42"), ("owner", "platform")],
        },
        TagRow {
            case: "the request names a key the instance already carries",
            identifier: "emu-snaptags-override",
            copy_tags: Some("true"),
            instance_tags: &[("cost-centre", "c-42"), ("owner", "platform")],
            requested_tags: &[("owner", "the-test")],
            expected: &[("cost-centre", "c-42"), ("owner", "the-test")],
        },
        TagRow {
            case: "an instance carrying no tags at all",
            identifier: "emu-snaptags-untagged",
            copy_tags: Some("true"),
            instance_tags: &[],
            requested_tags: &[("taken-by", "the-test")],
            expected: &[("taken-by", "the-test")],
        },
    ];

    for row in rows {
        let mut create: Vec<(String, String)> = tag_params(row.instance_tags);
        if let Some(value) = row.copy_tags {
            create.push(("CopyTagsToSnapshot".to_string(), value.to_string()));
        }
        available_instance(&router, row.case, row.identifier, &create).await;

        let snapshot_identifier = format!("{}-snap", row.identifier);
        let mut snapshot_request: Vec<(String, String)> = vec![
            (
                "DBSnapshotIdentifier".to_string(),
                snapshot_identifier.clone(),
            ),
            (
                "DBInstanceIdentifier".to_string(),
                row.identifier.to_string(),
            ),
        ];
        snapshot_request.extend(tag_params(row.requested_tags));
        let taken = expect_ok(
            row.case,
            call(&router, "CreateDBSnapshot", &snapshot_request).await,
        );
        // The create's own answer already carries them, so a caller that never reads the
        // snapshot back sees the same list.
        assert_eq!(
            reported_tags(&taken),
            owned(row.expected),
            "case {:?}: expected the create to report {:?}, got {taken}",
            row.case,
            owned(row.expected)
        );
        // And both readers of a snapshot's tags agree with it.
        let described = reach_available_snapshot(&router, row.case, &snapshot_identifier).await;
        assert_eq!(
            reported_tags(&described),
            owned(row.expected),
            "case {:?}: expected DescribeDBSnapshots to report {:?}, got {described}",
            row.case,
            owned(row.expected)
        );
        let listed = list_tags(&router, row.case, &snapshot_arn(&snapshot_identifier)).await;
        assert_eq!(
            listed,
            owned(row.expected),
            "case {:?}: expected ListTagsForResource to report {:?}, got {listed:?}",
            row.case,
            owned(row.expected)
        );
    }
}

/// One row of the event table: how the manual snapshot comes to exist.
struct EventRow {
    case: &'static str,
    instance: &'static str,
    snapshot: &'static str,
    /// Whether the snapshot is the final one a `DeleteDBInstance` takes rather than one a
    /// `CreateDBSnapshot` asks for.
    by_deleting_the_instance: bool,
}

/// The `Event$Message` of every event reported, in the order they are reported.
fn reported_messages(xml: &str) -> Vec<String> {
    subtrees(xml, "Event")
        .iter()
        .map(|event| text(event, "Message"))
        .collect()
}

/// `DescribeEvents` for one snapshot's own log.
async fn snapshot_events(
    router: &MultiServiceRouter,
    identifier: &str,
) -> (u16, String) {
    call(
        router,
        "DescribeEvents",
        &[
            ("SourceType", "db-snapshot"),
            ("SourceIdentifier", identifier),
        ],
    )
    .await
}

/// RULE: a manual snapshot records the published creation event at both ends of the change —
/// the start when it is accepted, the completion once it is `available`.
#[tokio::test]
async fn a_manual_snapshot_records_the_published_event_at_both_ends() {
    let router = emulator();

    let rows: &[EventRow] = &[
        EventRow {
            case: "a snapshot a caller asked for",
            instance: "emu-snapev-created",
            snapshot: "emu-snapev-created-snap",
            by_deleting_the_instance: false,
        },
        EventRow {
            case: "the final snapshot a delete takes",
            instance: "emu-snapev-final",
            snapshot: "emu-snapev-final-snap",
            by_deleting_the_instance: true,
        },
    ];

    for row in rows {
        available_instance(&router, row.case, row.instance, &[]).await;
        let started = match row.by_deleting_the_instance {
            true => call(
                &router,
                "DeleteDBInstance",
                &[
                    ("DBInstanceIdentifier", row.instance),
                    ("FinalDBSnapshotIdentifier", row.snapshot),
                ],
            )
            .await,
            false => call(
                &router,
                "CreateDBSnapshot",
                &[
                    ("DBSnapshotIdentifier", row.snapshot),
                    ("DBInstanceIdentifier", row.instance),
                ],
            )
            .await,
        };
        expect_ok(row.case, started);

        // The start is recorded by the call that accepted the snapshot; the completion is
        // owed by the clock, so it is not there yet.
        let at_the_start = expect_ok(
            row.case,
            snapshot_events(&router, row.snapshot).await,
        );
        assert_eq!(
            reported_messages(&at_the_start),
            vec![CREATING.to_string()],
            "case {:?}: the accepted snapshot records only its start: {at_the_start}",
            row.case
        );

        // Once the snapshot is available the completion is there too, in order, and the
        // events are the snapshot's own.
        reach_available_snapshot(&router, row.case, row.snapshot).await;
        let (body, _polls) = poll_until(
            row.case,
            &format!("the completion event of {}", row.snapshot),
            || snapshot_events(&router, row.snapshot),
            |status, body| status == 200 && reported_messages(body).len() >= 2,
        )
        .await;
        assert_eq!(
            reported_messages(&body),
            vec![CREATING.to_string(), CREATED.to_string()],
            "case {:?}: expected the start then the completion, got {body}",
            row.case
        );
        for event in subtrees(&body, "Event") {
            assert_eq!(
                text(&event, "SourceIdentifier"),
                row.snapshot,
                "case {:?}: an event of the snapshot is recorded under its identifier: \
                 {event}",
                row.case
            );
            assert_eq!(
                text(&event, "SourceArn"),
                snapshot_arn(row.snapshot),
                "case {:?}: an event of the snapshot carries its own ARN: {event}",
                row.case
            );
            assert_eq!(
                texts(&event, "EventCategory"),
                vec!["creation".to_string()],
                "case {:?}: both ends of taking a snapshot are creation events: {event}",
                row.case
            );
        }
    }
}
