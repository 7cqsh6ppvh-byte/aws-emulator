// SPDX-License-Identifier: CC0-1.0

//! The pre-signed URL an `AWS::CloudFormation::WaitConditionHandle` publishes IS that
//! resource's identity, wherever a client reads one.
//!
//! The rule under test: **the physical resource id of a wait condition handle — the pre-signed
//! `https` write target its `Ref` resolves to — is what EVERY reader of that resource's
//! physical id reports: the per-resource reads, the stack events a client follows the
//! operation through, and the `PhysicalResourceId` selector that answers which stack a
//! resource belongs to; it is unique to ONE handle of ONE stack, so two handles never share a
//! target and a URL addresses only the stack that published it, and it is unchanged by the
//! operation that created it settling. That last reader resolves its stack over the resources
//! a read of a stack REPORTS, so EVERY resource a client can read an id off — whatever its
//! type, and whether the operation that created it has settled or is still in flight —
//! addresses the stack holding it.**
//!
//! What the SHAPE of that value is, and what a write to it does, are pinned by the sibling
//! suite `wait_condition_handle_urls.rs`; this one pins the value's IDENTITY, which only a
//! reader that is not a per-resource read can show: an event stream reporting a handle under a
//! different id, or a lookup that cannot find the stack a published target belongs to, would
//! leave a client unable to tell which handle it had been handed.
//!
//! Every observation is one a client makes, over CloudFormation's own awsQuery wire, and the
//! signal that releases the wait is the plain, unsigned HTTP `PUT` to the published URL a
//! client really makes. Nothing here spells a URL out: bucket, key and signature are per-run
//! values, so every expectation is the value read back off the stack.
//!
//! The rows differ along what the rule generalises over: how many handles one template
//! declares, how their logical ids are spelled, the Region the stack belongs to, whether the
//! operation that created the resource has settled or is still in flight, the TYPE of the
//! resource an id is read off, and — for the uniqueness half — two stacks of one Region
//! declaring a handle under the SAME logical id.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::harness::{
    call_in, member, router_with_engine, wait_for_the_transition, xml_blocks, xml_text, REGION,
};

/// How long one poll of a stack's status waits before asking again, and how many times: a
/// stack's terminal status is clock-owed, so a client polls. The deadline is generous —
/// nothing here asserts on how fast the host runs.
const POLL_INTERVAL: ::std::time::Duration = ::std::time::Duration::from_millis(100);
const POLL_ATTEMPTS: usize = 300;

/// The suffix every status a stack operation in flight carries ends in.
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// The types a row declares: the handle whose identity is under test, and the wait condition
/// that holds the stack open on it.
const HANDLE_TYPE: &str = "AWS::CloudFormation::WaitConditionHandle";
const WAIT_TYPE: &str = "AWS::CloudFormation::WaitCondition";

/// The `Timeout` the wait condition of a row declares: generous, so nothing about the host's
/// speed decides whether the wait is still open when the signal arrives.
const WAIT_TIMEOUT: &str = "600";

/// `CreateStack` in one Region.
async fn create_in(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
    template: &str,
) -> (u16, String) {
    call_in(
        router,
        region,
        "CreateStack",
        &[member("StackName", name), member("TemplateBody", template)],
    )
    .await
}

/// `DescribeStacks` for one stack: its status and the whole body.
async fn describe(router: &MultiServiceRouter, region: &str, name: &str) -> (String, String) {
    let (status_code, body) =
        call_in(router, region, "DescribeStacks", &[member("StackName", name)]).await;
    assert_eq!(
        status_code, 200,
        "expected DescribeStacks to answer for {name:?}, got {status_code} with {body}"
    );
    (xml_text(&body, "StackStatus").unwrap_or_default(), body)
}

/// Poll until the stack leaves every `*_IN_PROGRESS` status, and answer the status it settled
/// in with the body that reported it.
async fn settled(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    name: &str,
) -> (String, String) {
    let mut last = (String::new(), String::new());
    for _ in 0..POLL_ATTEMPTS {
        last = describe(router, region, name).await;
        if !last.0.ends_with(IN_PROGRESS) {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: {name:?} never left an in-progress status; last was {:?} with {}",
        last.0, last.1
    );
}

/// The `PhysicalResourceId` one resource of a stack reports, read through the
/// `LogicalResourceId` filter so the answer carries that resource alone.
async fn physical_id(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let (status_code, body) = call_in(
        router,
        region,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical_id),
        ],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "expected DescribeStackResource to answer for {stack:?}/{logical_id:?}, got \
         {status_code} with {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// What `DescribeStackResources` answers for the stack a `PhysicalResourceId` belongs to — the
/// selector that names a stack through one of its resources rather than by name: the stack's
/// own name, and every `(LogicalResourceId, PhysicalResourceId)` it reported.
async fn stack_of_physical_id(
    router: &MultiServiceRouter,
    region: &str,
    physical_resource_id: &str,
) -> (String, BTreeMap<String, String>) {
    let (status_code, body) = call_in(
        router,
        region,
        "DescribeStackResources",
        &[member("PhysicalResourceId", physical_resource_id)],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "expected DescribeStackResources to find the stack holding \
         {physical_resource_id:?}, got {status_code} with {body}"
    );
    (
        xml_text(&body, "StackName").unwrap_or_default(),
        reported_ids(&body),
    )
}

/// `DescribeStackResources` for a whole stack by NAME: every
/// `(LogicalResourceId, PhysicalResourceId)` it reports.
async fn described_ids(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
) -> BTreeMap<String, String> {
    let (status_code, body) = call_in(
        router,
        region,
        "DescribeStackResources",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "expected DescribeStackResources to answer for {stack:?}, got {status_code} with {body}"
    );
    reported_ids(&body)
}

/// Every `(LogicalResourceId, PhysicalResourceId)` a reported resource carries, read per
/// RESOURCE rather than off the parallel lists of the whole answer: a resource whose creation
/// its owning service has not minted an identifier for reports no `PhysicalResourceId` at all
/// (the member is optional), so the members of one reported resource are what say which id
/// belongs to which.
fn reported_ids(body: &str) -> BTreeMap<String, String> {
    xml_blocks(body, "member")
        .into_iter()
        .filter_map(|resource| {
            Some((
                xml_text(&resource, "LogicalResourceId")?,
                xml_text(&resource, "PhysicalResourceId").unwrap_or_default(),
            ))
        })
        .collect()
}

/// Every `PhysicalResourceId` the stack's event stream reports for `logical_id`, read per
/// EVENT rather than off the parallel lists of the whole answer: an event whose resource had
/// no physical id yet carries none, so the members of one event are what say which id was
/// reported for which resource.
async fn event_ids(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
) -> Vec<String> {
    let (status_code, body) = call_in(
        router,
        region,
        "DescribeStackEvents",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "expected DescribeStackEvents to answer for {stack:?}, got {status_code} with {body}"
    );
    xml_blocks(&body, "member")
        .into_iter()
        .filter(|event| xml_text(event, "LogicalResourceId").as_deref() == Some(logical_id))
        .filter_map(|event| xml_text(&event, "PhysicalResourceId"))
        .filter(|physical| !physical.is_empty())
        .collect()
}

/// One raw write to a published URL: no credential of any kind, as a pre-signed URL is
/// followed.
async fn signal(router: &MultiServiceRouter, case: &str, url: &str, document: &str) {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default()
        .to_string();
    let request = http::Request::builder()
        .method("PUT")
        .uri(url)
        .header("host", host)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(document.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    assert_eq!(
        status, 200,
        "case {case:?}: expected the signal to be accepted, got {status} with {}",
        String::from_utf8_lossy(response.body())
    );
}

/// The least that has to hold of a published value for the identity assertions to mean
/// anything: it is an absolute `https` target carrying a pre-signing query. The whole SHAPE is
/// pinned by the sibling suite named in this module's header.
fn assert_is_a_published_target(case: &str, logical_id: &str, url: &str) {
    assert!(
        url.starts_with("https://"),
        "case {case:?}: expected {logical_id} to publish an absolute https target, got {url:?}"
    );
    assert!(
        url.contains("X-Amz-Signature"),
        "case {case:?}: expected {logical_id}'s target to carry the pre-signing query, got \
         {url:?}"
    );
}

/// One row of the identity table.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The Region the stack belongs to: a stack is read in the Region its request is signed
    /// for, and so is the lookup by physical id.
    region: &'static str,
    /// The logical ids the template declares handles under. The FIRST is the one the row's
    /// wait condition waits on.
    handles: &'static [&'static str],
}

/// The class the rule covers: a template declaring at least one wait condition handle,
/// however many it declares, however their logical ids are spelled, in whichever Region the
/// stack belongs to.
const ROWS: &[Row] = &[
    Row {
        case: "one handle in the Region the suite signs for",
        stack: "handle-identity-one",
        region: REGION,
        handles: &["Handle"],
    },
    Row {
        case: "three handles, one with a logical id at the length a template may declare",
        stack: "handle-identity-many",
        region: REGION,
        handles: &[
            "Gate",
            "Gate2",
            "AVeryLongWaitConditionHandleLogicalId0123456789012345",
        ],
    },
    Row {
        case: "a handle of a stack in another Region",
        stack: "handle-identity-elsewhere",
        region: "eu-west-1",
        handles: &["Handle"],
    },
];

/// The template one row deploys: one handle per logical id, and a wait condition on the first
/// of them, so the stack is held open while its handles' identities are read.
fn template(handles: &[&str]) -> String {
    let mut resources = serde_json::Map::new();
    for handle in handles {
        resources.insert((*handle).to_string(), json!({ "Type": HANDLE_TYPE }));
    }
    resources.insert(
        "Wait".to_string(),
        json!({
            "Type": WAIT_TYPE,
            "Properties": {
                "Handle": { "Ref": handles[0] },
                "Timeout": WAIT_TIMEOUT,
                "Count": "1",
            },
        }),
    );
    json!({ "Resources": resources }).to_string()
}

/// RULE: every reader of a handle's physical resource id reports the target the handle
/// published — the per-resource read, the stack's event stream and the lookup that answers
/// which stack a physical resource id belongs to — the targets of two handles differ, and the
/// operation settling leaves each one as it was.
#[tokio::test]
async fn every_reader_reports_the_target_the_handle_published() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = router_with_engine();
        let (status_code, created) =
            create_in(&router, row.region, row.stack, &template(row.handles)).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {status_code} with {created}"
        );
        // The stack is HELD at its wait condition, so the handles' identities are read while
        // the operation that published them is still in flight — which is when a client that
        // has to signal one reads it.
        wait_for_the_transition().await;
        let (status, body) = describe(&router, row.region, row.stack).await;
        assert_eq!(
            status, "CREATE_IN_PROGRESS",
            "case {case:?}: the stack must be held until the handle is signalled, got {body}"
        );

        let mut published: BTreeMap<&str, String> = BTreeMap::new();
        for &logical_id in row.handles {
            let url = physical_id(&router, row.region, row.stack, logical_id).await;
            assert_is_a_published_target(case, logical_id, &url);
            // The lookup that names a stack through one of its resources: a published target
            // IS such an id, so it answers the stack that published it, with that handle
            // reported under the same value.
            let (named, reported) = stack_of_physical_id(&router, row.region, &url).await;
            assert_eq!(
                named, row.stack,
                "case {case:?}: expected {url:?} to address the stack that published it, got \
                 {named:?}"
            );
            assert_eq!(
                reported.get(logical_id).map(String::as_str),
                Some(url.as_str()),
                "case {case:?}: expected the stack found by {logical_id}'s target to report it \
                 under that target, got {reported:?}"
            );
            published.insert(logical_id, url);
        }
        let distinct: BTreeSet<&String> = published.values().collect();
        assert_eq!(
            distinct.len(),
            published.len(),
            "case {case:?}: every handle publishes a target of its own, got {published:?}"
        );

        // The signal releases the wait, so the operation that published the targets settles —
        // and none of them is anything else afterwards.
        let holding = published[row.handles[0]].clone();
        signal(
            &router,
            case,
            &holding,
            &json!({ "Status": "SUCCESS", "UniqueId": "released" }).to_string(),
        )
        .await;
        let (status, body) = settled(&router, row.region, case, row.stack).await;
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: expected the signal to release the wait, got {status} with {body}"
        );
        for &logical_id in row.handles {
            let after = physical_id(&router, row.region, row.stack, logical_id).await;
            assert_eq!(
                after,
                published[logical_id],
                "case {case:?}: expected {logical_id} to keep the target it published across \
                 the operation settling, got {after:?}"
            );
            // The event stream is the record of the operation a client follows, and what it
            // says about a resource's identity is that same target — never a name of its own.
            let reported = event_ids(&router, row.region, row.stack, logical_id).await;
            assert!(
                !reported.is_empty(),
                "case {case:?}: expected the events of {logical_id} to report the target it \
                 published, got none"
            );
            assert!(
                reported.iter().all(|seen| *seen == after),
                "case {case:?}: expected every event of {logical_id} to report {after:?}, got \
                 {reported:?}"
            );
        }
    }
}

/// RULE: a published target belongs to ONE handle of ONE stack — two stacks of a Region that
/// declare a handle under the same logical id publish different targets, and each addresses
/// only the stack that published it.
#[tokio::test]
async fn a_published_target_addresses_only_the_stack_that_published_it() {
    let case = "two stacks of one Region declaring a handle under the same logical id";
    let (router, _engine) = router_with_engine();
    let logical_id = "Handle";
    let stacks = ["handle-identity-first", "handle-identity-second"];
    let mut published: Vec<String> = Vec::new();
    for stack in stacks {
        let body = json!({ "Resources": { logical_id: { "Type": HANDLE_TYPE } } }).to_string();
        let (status_code, created) = create_in(&router, REGION, stack, &body).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected CreateStack to be accepted for {stack:?}, got \
             {status_code} with {created}"
        );
        let (status, described) = settled(&router, REGION, case, stack).await;
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: expected {stack:?} to be created, got {status} with {described}"
        );
        let url = physical_id(&router, REGION, stack, logical_id).await;
        assert_is_a_published_target(case, logical_id, &url);
        published.push(url);
    }
    assert_ne!(
        published[0], published[1],
        "case {case:?}: two stacks must not publish one target, got {published:?}"
    );
    for (stack, url) in stacks.iter().zip(&published) {
        let (named, _) = stack_of_physical_id(&router, REGION, url).await;
        assert_eq!(
            &named, stack,
            "case {case:?}: expected {url:?} to address {stack:?}, got {named:?}"
        );
    }
}

/// One row of the table over the resources a read of a stack reports.
struct HoldingRow {
    case: &'static str,
    stack: &'static str,
    /// Whether the stack declares a wait condition, which holds its create open: the rule has
    /// to hold of a resource an operation STILL IN FLIGHT created as much as of one a
    /// completed operation installed.
    held: bool,
    /// The `TopicName` the row's Amazon SNS topic is declared with, so the two rows name
    /// different topics.
    topic: &'static str,
    /// The resources whose reported id must address the stack, which the row asserts are all
    /// reported: a row that reported nothing would assert nothing.
    addressable: &'static [&'static str],
}

/// The class the rule covers: a stack whose create is still in flight behind a wait condition,
/// and one whose create completed — each declaring resources of more than one type, so what is
/// asserted is not special to a wait condition handle.
const HOLDING_ROWS: &[HoldingRow] = &[
    HoldingRow {
        case: "a stack whose create is held open at a wait condition",
        stack: "handle-identity-held",
        held: true,
        topic: "handle-identity-held-topic",
        addressable: &["Handle", "Topic"],
    },
    HoldingRow {
        case: "a stack whose create completed",
        stack: "handle-identity-settled",
        held: false,
        topic: "handle-identity-settled-topic",
        addressable: &["Handle", "Topic"],
    },
];

/// The template one row deploys: a wait condition handle and an Amazon SNS topic — neither
/// waiting on anything — plus, for a held row, the wait condition that keeps the create open.
fn holding_template(row: &HoldingRow) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert("Handle".to_string(), json!({ "Type": HANDLE_TYPE }));
    resources.insert(
        "Topic".to_string(),
        json!({ "Type": "AWS::SNS::Topic", "Properties": { "TopicName": row.topic } }),
    );
    if row.held {
        resources.insert(
            "Wait".to_string(),
            json!({
                "Type": WAIT_TYPE,
                "Properties": {
                    "Handle": { "Ref": "Handle" },
                    "Timeout": WAIT_TIMEOUT,
                    "Count": "1",
                },
            }),
        );
    }
    json!({ "Resources": resources }).to_string()
}

/// RULE: the stack a `PhysicalResourceId` names is resolved over the resources a read of a
/// stack REPORTS, so every resource a client can read an id off addresses the stack holding
/// it — whatever its type, and whether the operation that created it has settled or is still
/// in flight.
#[tokio::test]
async fn every_reported_resource_addresses_the_stack_holding_it() {
    for row in HOLDING_ROWS {
        let case = row.case;
        let (router, _engine) = router_with_engine();
        let (status_code, created) =
            create_in(&router, REGION, row.stack, &holding_template(row)).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {status_code} with {created}"
        );
        let status = if row.held {
            wait_for_the_transition().await;
            describe(&router, REGION, row.stack).await.0
        } else {
            settled(&router, REGION, case, row.stack).await.0
        };
        let expected = if row.held {
            "CREATE_IN_PROGRESS"
        } else {
            "CREATE_COMPLETE"
        };
        assert_eq!(
            status, expected,
            "case {case:?}: expected the stack to be {expected} when its resources are read, \
             got {status}"
        );

        let reported = described_ids(&router, REGION, row.stack).await;
        for logical_id in row.addressable {
            let physical = reported.get(*logical_id).cloned().unwrap_or_default();
            assert!(
                !physical.is_empty(),
                "case {case:?}: expected the stack to report an id for {logical_id}, got \
                 {reported:?}"
            );
            let (named, through) = stack_of_physical_id(&router, REGION, &physical).await;
            assert_eq!(
                named, row.stack,
                "case {case:?}: expected {logical_id}'s id {physical:?} to address the stack \
                 holding it, got {named:?}"
            );
            // Reached through one of its resources or by name, a stack reports the same
            // resources: the selector decides which stack, never what is in it.
            assert_eq!(
                through, reported,
                "case {case:?}: expected the stack found through {logical_id} to report what it \
                 reports by name, got {through:?}"
            );
        }
    }
}
