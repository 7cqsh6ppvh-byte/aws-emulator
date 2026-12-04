// SPDX-License-Identifier: CC0-1.0

//! Amazon EventBridge Scheduler as an OWNING service of this API.
//!
//! The rule under test: this API is a per-ARN VIEW over the owning service's own tag
//! store. For every ARN of a request, the service that owns the ARN's namespace resolves
//! it and holds its tags — so a tag written here is the tag that service reports, a tag
//! that service wrote is discoverable here, and an ARN the owning service holds no
//! resource for is reported in `FailedResourcesMap` keyed by that ARN, carrying that
//! service's own HTTP status, error code and message, while every other ARN of the same
//! batch is written.
//!
//! Scheduler holds the tag set of a schedule GROUP, so the group's record is the one tag
//! home: `scheduler:ListTagsForResource`, `GetResources` and the tag writes of both APIs
//! read and write ONE set.
//!
//! Every test drives the real wire path over ONE engine carrying both services, which is
//! how the emulator runs: this API's awsJson front door (`POST /` with an `X-Amz-Target`)
//! and Scheduler's restJson1 one (`/schedule-groups/{Name}`, `/tags/{ResourceArn}`).
//!
//! The tables span what the rule generalises over: how many tags a group carries and where
//! they came from (a create, this API, Scheduler's own `TagResource`), the group name's
//! shape, the built-in group every account holds without creating it, and the ways an ARN
//! of this namespace can name no group — a name never created, one whose deletion has been
//! materialised, and a name differing only in case. The group nobody created, batched
//! beside one live group, is one row.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_resourcegroupstaggingapi_resourcegroupstaggingapi_20170126::EmulatedService;
use service_com_amazonaws_scheduler_awschronosservice as owner_scheduler;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and therefore the one both endpoints
/// serve. Deliberately not either service's fallback Region, so an ARN or a projection
/// that ignored the request's credential scope would be visible.
const REGION: &str = "eu-west-2";

/// The SigV4 signing names the router routes on.
const TAGGING: &str = "tagging";
const SCHEDULER: &str = "scheduler";

/// How long a condition the clock owes is waited for before the test gives up. Generous:
/// the test polls for the condition, so a loaded host only makes it loop more.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// One pass of a poll loop. Short relative to [`SETTLE_DEADLINE`], so the loop observes
/// the condition soon after it holds without pinning a core.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The account segment every emulated ARN carries.
fn account_id() -> &'static str {
    engine::emulator_account_id()
}

/// The ARN `CreateScheduleGroup` mints for `name` in the serving Region.
fn group_arn(name: &str) -> String {
    format!(
        "arn:aws:scheduler:{REGION}:{}:schedule-group/{name}",
        account_id()
    )
}

/// A router carrying the tagging API and EventBridge Scheduler over ONE engine — the
/// arrangement `core/router` builds.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The tests exercise handler behaviour, not SigV4: the `Authorization` header below is
    // present because it is what routes a request to a signing name, not to be verified.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(owner_scheduler::EmulatedService::new(engine));
    router
}

/// Percent-encode one URI path segment, the way an SDK does: an ARN carries `:` and `/`,
/// and `/tags/{ResourceArn}` is a single non-greedy label, so everything but the
/// alphanumerics is encoded for the value to survive the server's percent-decode unchanged.
fn encode_label(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// Dispatch one request and return its HTTP status and parsed body. An empty body parses
/// as `null`.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    signing_name: &str,
    target: Option<&str>,
    content_type: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", content_type)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0"
            ),
        );
    if let Some(target) = target {
        builder = builder.header("x-amz-target", target);
    }
    let body = body.map_or_else(bytes::Bytes::new, |json| {
        bytes::Bytes::from(json.to_string())
    });
    let request = builder.body(body).expect("a well-formed test request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// One tagging-API operation.
async fn tagging(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    dispatch(
        router,
        "POST",
        "/",
        TAGGING,
        Some(&format!("ResourceGroupsTaggingAPI_20170126.{operation}")),
        "application/x-amz-json-1.1",
        Some(body),
    )
    .await
}

/// One tagging-API operation that must answer 200.
async fn tagging_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, parsed) = tagging(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must answer 200, got {status} with body {parsed}"
    );
    parsed
}

/// One Scheduler operation, on its restJson1 front door.
async fn scheduler(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    dispatch(
        router,
        method,
        uri,
        SCHEDULER,
        None,
        "application/json",
        body,
    )
    .await
}

/// The wire error code restJson1 puts in `__type`, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("")
        .to_string()
}

/// The message a restJson1 error carries, whichever casing the envelope spells it with.
fn error_message(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// `CreateScheduleGroup`, answering the ARN that service minted.
///
/// The create carries the `ClientToken` EventBridge Scheduler requires of it, the way every
/// SDK client supplies that `@idempotencyToken` member.
async fn create_group(router: &MultiServiceRouter, name: &str, tags: &[(&str, &str)]) -> String {
    let mut body = json!({ "ClientToken": "rgta-create-token" });
    if !tags.is_empty() {
        body["Tags"] = tags
            .iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect::<Vec<Value>>()
            .into();
    }
    let (status, parsed) = scheduler(
        router,
        "POST",
        &format!("/schedule-groups/{name}"),
        Some(body),
    )
    .await;
    assert_eq!(
        status, 200,
        "creating the group {name:?} must answer 200, got {status} with body {parsed}"
    );
    let minted = parsed["ScheduleGroupArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no ScheduleGroupArn in {parsed}"))
        .to_string();
    assert_eq!(
        minted,
        group_arn(name),
        "the group {name:?} must be minted in the serving Region and account"
    );
    minted
}

/// The tag map Scheduler's own `ListTagsForResource` reports for one ARN.
async fn scheduler_tags(router: &MultiServiceRouter, arn: &str) -> BTreeMap<String, String> {
    let (status, body) = scheduler(
        router,
        "GET",
        &format!("/tags/{}", encode_label(arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "ListTagsForResource({arn}) must answer 200, got {status} with body {body}"
    );
    body["Tags"]
        .as_array()
        .unwrap_or_else(|| panic!("a ListTagsForResource body with no Tags: {body}"))
        .iter()
        .map(|tag| {
            (
                tag["Key"].as_str().expect("Tag.Key").to_string(),
                tag["Value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// `scheduler:TagResource`: that service's OWN tag write.
async fn scheduler_tag(
    router: &MultiServiceRouter,
    arn: &str,
    tags: &[(&str, &str)],
) -> (u16, Value) {
    scheduler(
        router,
        "POST",
        &format!("/tags/{}", encode_label(arn)),
        Some(json!({
            "Tags": tags
                .iter()
                .map(|(key, value)| json!({ "Key": key, "Value": value }))
                .collect::<Vec<Value>>(),
        })),
    )
    .await
}

/// The ARNs of a `GetResources` page, in the order the service returned them.
fn page_arns(body: &Value) -> Vec<String> {
    body["ResourceTagMappingList"]
        .as_array()
        .unwrap_or_else(|| panic!("a GetResources body with no ResourceTagMappingList: {body}"))
        .iter()
        .map(|mapping| {
            mapping["ResourceARN"]
                .as_str()
                .unwrap_or_else(|| panic!("a mapping with no ResourceARN: {mapping}"))
                .to_string()
        })
        .collect()
}

/// The tag map a `GetResources` page reports for one ARN.
fn page_tags(body: &Value, arn: &str) -> BTreeMap<String, String> {
    let mapping = body["ResourceTagMappingList"]
        .as_array()
        .unwrap_or_else(|| panic!("a GetResources body with no ResourceTagMappingList: {body}"))
        .iter()
        .find(|mapping| mapping["ResourceARN"] == json!(arn))
        .unwrap_or_else(|| panic!("{arn} is not in the page: {body}"));
    mapping["Tags"]
        .as_array()
        .unwrap_or_else(|| panic!("a mapping with no Tags: {mapping}"))
        .iter()
        .map(|tag| {
            (
                tag["Key"].as_str().expect("Tag.Key").to_string(),
                tag["Value"].as_str().expect("Tag.Value").to_string(),
            )
        })
        .collect()
}

/// `GetResources` restricted to one ARN.
async fn resources_for(router: &MultiServiceRouter, arn: &str) -> Value {
    tagging_ok(router, "GetResources", json!({ "ResourceARNList": [arn] })).await
}

/// The ARNs `GetResources` reports for one request, sorted.
async fn query_arns(router: &MultiServiceRouter, request: Value) -> Vec<String> {
    let body = tagging_ok(router, "GetResources", request).await;
    let mut arns = page_arns(&body);
    arns.sort();
    arns
}

/// A tag map as the expected `BTreeMap`.
fn expected(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// One schedule group a case drives the loop over: how it comes into being and the tags it
/// already holds before this API touches it.
struct Row {
    case: &'static str,
    name: &'static str,
    /// The tags the group's create carried.
    created_with: &'static [(&'static str, &'static str)],
    /// Whether a `CreateScheduleGroup` call mints it at all: the built-in group every
    /// account holds is addressable without one.
    created: bool,
}

/// The groups the tables below span: the tag counts a create can carry (none, one, several),
/// the shapes a `ScheduleGroupName` takes (`^[0-9a-zA-Z-_.]+$`, so dots, dashes and
/// underscores), and the built-in group the account holds without a create.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a group created with one tag",
            name: "tagged-group",
            created_with: &[("sim2real", "seeded")],
            created: true,
        },
        Row {
            case: "a group created with three tags",
            name: "Billing_Pipeline.v2",
            created_with: &[
                ("Environment", "prod"),
                ("Project", "project1"),
                ("owner", "billing"),
            ],
            created: true,
        },
        Row {
            case: "a group created with no tags",
            name: "untagged.group",
            created_with: &[],
            created: true,
        },
        Row {
            case: "the built-in group no call created",
            name: "default",
            created_with: &[],
            created: false,
        },
    ]
}

/// Bring one row's group into being, when a call mints it at all.
async fn seed(router: &MultiServiceRouter, row: &Row) -> String {
    if row.created {
        create_group(router, row.name, row.created_with).await
    } else {
        group_arn(row.name)
    }
}

/// Look again until `condition` holds, or [`SETTLE_DEADLINE`] passes. The test waits for
/// the CONDITION, never for a fixed span, so it cannot depend on how fast the host runs.
async fn poll_until<F, Fut>(case: &str, what: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        if condition().await {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {what} did not hold within the deadline"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The tags a Scheduler create recorded are the group's own, so `GetResources` reports them
/// with no tagging call in between — and that service's own `ListTagsForResource` reports
/// the same pairs, because there is ONE tag set and both operations read it. A group
/// carrying no tag is in neither answer: "GetResources does not return untagged resources."
#[tokio::test]
async fn create_time_scheduler_tags_are_reported_by_get_resources() {
    let router = emulator();
    for row in rows() {
        let arn = seed(&router, &row).await;
        let want = expected(row.created_with);

        let page = resources_for(&router, &arn).await;
        let arns = page_arns(&page);
        if row.created_with.is_empty() {
            assert!(
                arns.is_empty(),
                "case {:?}: an untagged group must not be reported, got {arns:?}",
                row.case
            );
        } else {
            assert_eq!(
                arns,
                vec![arn.clone()],
                "case {:?}: expected exactly one mapping for {arn}, got {arns:?}",
                row.case
            );
            let got = page_tags(&page, &arn);
            assert_eq!(
                got, want,
                "case {:?}: expected GetResources to report {want:?} for {arn}, got {got:?}",
                row.case
            );
        }

        let echoed = scheduler_tags(&router, &arn).await;
        assert_eq!(
            echoed, want,
            "case {:?}: expected ListTagsForResource to report {want:?} for {arn}, got \
             {echoed:?}",
            row.case
        );
    }
}

/// Scheduler holds the tag set of the group this API is asked to tag, so the group has ONE
/// tag home: that service's own record. A tag written through this API is immediately the
/// tag `scheduler:ListTagsForResource` reports, the keys the create recorded are left
/// exactly as they were, a tag Scheduler's own `TagResource` wrote is reported here, and an
/// untag through this API removes the key from that same record.
#[tokio::test]
async fn tags_written_through_this_api_are_schedulers_own_tags() {
    let router = emulator();
    for row in rows() {
        let arn = seed(&router, &row).await;

        let body = tagging_ok(
            &router,
            "TagResources",
            json!({
                "ResourceARNList": [&arn],
                "Tags": { "sim2real-costcentre": "cc-42", "sim2real-owner": "platform" },
            }),
        )
        .await;
        assert_eq!(
            body["FailedResourcesMap"],
            json!({}),
            "case {:?}: expected no failed resource for {arn}, got {}",
            row.case,
            body["FailedResourcesMap"]
        );

        let mut want = expected(row.created_with);
        want.insert("sim2real-costcentre".to_string(), "cc-42".to_string());
        want.insert("sim2real-owner".to_string(), "platform".to_string());
        let got = scheduler_tags(&router, &arn).await;
        assert_eq!(
            got, want,
            "case {:?}: expected ListTagsForResource to report {want:?} for {arn}, got {got:?}",
            row.case
        );

        // The group is discoverable BY the tag this API just wrote, among the resources of
        // that service, carrying its whole tag set.
        let selected = query_arns(
            &router,
            json!({
                "TagFilters": [{ "Key": "sim2real-costcentre", "Values": ["cc-42"] }],
                "ResourceTypeFilters": ["scheduler"],
            }),
        )
        .await;
        assert_eq!(
            selected,
            vec![arn.clone()],
            "case {:?}: expected the tag query to select {arn}, got {selected:?}",
            row.case
        );
        let page = resources_for(&router, &arn).await;
        let got = page_tags(&page, &arn);
        assert_eq!(
            got, want,
            "case {:?}: expected GetResources to report {want:?} for {arn}, got {got:?}",
            row.case
        );

        // A tag written by that service's OWN API lands in the same set.
        let (status, answered) = scheduler_tag(&router, &arn, &[("sim2real-team", "finance")]).await;
        assert_eq!(
            status, 200,
            "case {:?}: scheduler:TagResource must answer 200, got {status} with body {answered}",
            row.case
        );
        want.insert("sim2real-team".to_string(), "finance".to_string());
        let page = resources_for(&router, &arn).await;
        let got = page_tags(&page, &arn);
        assert_eq!(
            got, want,
            "case {:?}: expected GetResources to report {want:?} for {arn}, got {got:?}",
            row.case
        );

        // And an untag through this API removes the key from that one record.
        let body = tagging_ok(
            &router,
            "UntagResources",
            json!({
                "ResourceARNList": [&arn],
                "TagKeys": ["sim2real-costcentre", "sim2real-owner"],
            }),
        )
        .await;
        assert_eq!(
            body["FailedResourcesMap"],
            json!({}),
            "case {:?}: expected no failed resource for {arn}, got {}",
            row.case,
            body["FailedResourcesMap"]
        );
        want.remove("sim2real-costcentre");
        want.remove("sim2real-owner");
        let got = scheduler_tags(&router, &arn).await;
        assert_eq!(
            got, want,
            "case {:?}: expected the untag to leave {want:?} on {arn}, got {got:?}",
            row.case
        );
        let selected = query_arns(
            &router,
            json!({
                "TagFilters": [{ "Key": "sim2real-costcentre" }],
                "ResourceTypeFilters": ["scheduler"],
            }),
        )
        .await;
        assert!(
            selected.is_empty(),
            "case {:?}: expected the removed key to select nothing, got {selected:?}",
            row.case
        );
    }
}

/// `ResourceTypeFilters` select Scheduler resources by the `service[:resourceType]` key
/// their ARN carries: the bare service token and the qualified one both select a schedule
/// group, and a type nothing answers to is an empty page, not an error.
#[tokio::test]
async fn resource_type_filters_select_schedule_groups() {
    let router = emulator();
    let mut tagged: Vec<String> = Vec::new();
    for row in rows() {
        let arn = seed(&router, &row).await;
        if !row.created_with.is_empty() {
            tagged.push(arn);
        }
    }
    tagged.sort();

    // (case, filters, the ARNs they must select). Source for the key: "the string for each
    // service name and resource type is the same as that embedded in a resource's ARN"
    // (`GetResourcesInput.ResourceTypeFilters`), and a schedule group's ARN carries
    // `schedule-group/<name>`.
    let cases: Vec<(&str, Vec<&str>, Vec<String>)> = vec![
        ("the bare service token", vec!["scheduler"], tagged.clone()),
        (
            "the qualified resource type",
            vec!["scheduler:schedule-group"],
            tagged.clone(),
        ),
        // A schedule carries no tag set of its own, so nothing answers to this kind.
        (
            "a kind nothing tagged",
            vec!["scheduler:schedule"],
            Vec::new(),
        ),
    ];
    for (case, filters, want) in cases {
        let got = query_arns(&router, json!({ "ResourceTypeFilters": filters })).await;
        assert_eq!(
            got, want,
            "case {case:?}: expected ResourceTypeFilters={filters:?} to select {want:?}, got \
             {got:?}"
        );
    }
}

/// An ARN of this namespace that Scheduler holds no group for is answered per RESOURCE,
/// with that service's own refusal: its `ResourceNotFoundException`, its 404 and the
/// sentence it words a missing group in. The other ARNs of the same batch are tagged,
/// nothing is created for the failed entry, and the same holds for `UntagResources`.
#[tokio::test]
async fn a_missing_schedule_group_in_a_batch_carries_schedulers_own_refusal() {
    let router = emulator();
    let live = create_group(&router, "live-group", &[("sim2real", "seeded")]).await;

    // A group whose deletion this service has already materialised is as missing as a name
    // nobody ever created: the rows differ along HOW the name comes to name nothing.
    let deleted = create_group(&router, "deleted-group", &[]).await;
    let (status, body) = scheduler(
        &router,
        "DELETE",
        "/schedule-groups/deleted-group?clientToken=rgta-delete-deleted-group",
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "DeleteScheduleGroup must answer 200, got {status} with body {body}"
    );
    poll_until("a group whose deletion came due", "the group to be gone", || {
        let router = &router;
        async move {
            let (status, _) = scheduler(router, "GET", "/schedule-groups/deleted-group", None).await;
            status == 404
        }
    })
    .await;

    let cases: Vec<(&str, String, String)> = vec![
        (
            "a group nobody created",
            group_arn("never-created"),
            "never-created".to_string(),
        ),
        (
            "a name differing only in case from a live group",
            group_arn("Live-Group"),
            "Live-Group".to_string(),
        ),
        (
            "a name whose shape a group could take",
            group_arn("ghost.group_1-2"),
            "ghost.group_1-2".to_string(),
        ),
        (
            "a group whose deletion came due",
            deleted.clone(),
            "deleted-group".to_string(),
        ),
    ];

    for (case, arn, name) in cases {
        // Scheduler's own not-found sentence, as its own refusal words it, with the group
        // name taken from the ARN.
        let (status, refused) = scheduler(
            &router,
            "GET",
            &format!("/schedule-groups/{name}"),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: GetScheduleGroup must report the group missing, got {status} with \
             body {refused}"
        );
        let sentence = error_message(&refused);

        for (operation, request) in [
            (
                "TagResources",
                json!({
                    "ResourceARNList": [&arn, &live],
                    "Tags": { "sim2real-owner": "platform" },
                }),
            ),
            (
                "UntagResources",
                json!({ "ResourceARNList": [&arn, &live], "TagKeys": ["sim2real-owner"] }),
            ),
        ] {
            let body = tagging_ok(&router, operation, request).await;
            let failures = body["FailedResourcesMap"]
                .as_object()
                .unwrap_or_else(|| panic!("no FailedResourcesMap in {body}"));
            assert_eq!(
                failures.keys().collect::<Vec<&String>>(),
                vec![&arn],
                "case {case:?} ({operation}): expected exactly {arn} to fail, got {:?}",
                failures.keys().collect::<Vec<&String>>()
            );
            let failure = &failures[&arn];
            assert_eq!(
                (
                    failure["StatusCode"].clone(),
                    failure["ErrorCode"].clone(),
                    failure["ErrorMessage"].clone(),
                ),
                (
                    json!(404),
                    json!("ResourceNotFoundException"),
                    json!(sentence),
                ),
                "case {case:?} ({operation}): expected the owning service's own 404 refusal \
                 for {arn}, got {failure}"
            );
        }

        // Nothing was created for the failed entry: that service still reports the group
        // missing, with the same sentence, and no mapping answers to the ARN.
        let (status, after) = scheduler(
            &router,
            "GET",
            &format!("/schedule-groups/{name}"),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&after).as_str(), error_message(&after)),
            (404, "ResourceNotFoundException", sentence.clone()),
            "case {case:?}: a failed entry must create nothing, got {status} with body {after}"
        );
        let page = resources_for(&router, &arn).await;
        let arns = page_arns(&page);
        assert!(
            arns.is_empty(),
            "case {case:?}: expected no mapping for {arn}, got {arns:?}"
        );
    }

    // The live group in every batch above did carry the write, and the last untag removed
    // it again — the per-resource failures changed nothing about it.
    let got = scheduler_tags(&router, &live).await;
    assert_eq!(
        got,
        expected(&[("sim2real", "seeded")]),
        "the live group of the batch must keep its own tags, got {got:?}"
    );
}

/// A group whose removal the clock has already made due is gone from the owning service, so
/// this API stops reporting it — while the group beside it, which no deletion touched, keeps
/// its row.
#[tokio::test]
async fn a_schedule_group_whose_deletion_came_due_leaves_the_index() {
    let router = emulator();
    let going = create_group(&router, "going-group", &[("sim2real", "seeded")]).await;
    let staying = create_group(&router, "staying-group", &[("sim2real", "seeded")]).await;

    let (status, body) = scheduler(
        &router,
        "DELETE",
        "/schedule-groups/going-group?clientToken=rgta-delete-going-group",
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "DeleteScheduleGroup must answer 200, got {status} with body {body}"
    );

    poll_until(
        "a deletion that came due",
        "the deleted group to leave the index",
        || {
            let router = &router;
            let going = going.clone();
            async move {
                !query_arns(router, json!({ "ResourceTypeFilters": ["scheduler"] }))
                    .await
                    .contains(&going)
            }
        },
    )
    .await;

    let reported = query_arns(&router, json!({ "ResourceTypeFilters": ["scheduler"] })).await;
    assert_eq!(
        reported,
        vec![staying.clone()],
        "case \"a deletion that came due\": expected only {staying} to be reported, got \
         {reported:?}"
    );
}
