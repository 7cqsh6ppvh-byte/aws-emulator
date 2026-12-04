// SPDX-License-Identifier: CC0-1.0

//! Every limit this service PUBLISHES is the bound the model snapshot declares for it.
//!
//! RULE: where this service states a limit in its own sentence, or applies one to the page it
//! builds, the number it uses is the bound its own model declares for the shape that member
//! targets — the `@length` of a string, a list or a map, and the `@range` of a page-size
//! integer — so the answer at the bound and the answer one past it move with the snapshot
//! rather than with a number kept beside it.
//!
//! The rule is worth a suite of its own because those bounds are the only model facts this
//! crate restates in Rust. Everything else a snapshot says reaches the wire through the
//! generated schemas: a member renamed, retargeted or dropped fails the compile, and a
//! constraint the request boundary applies follows the snapshot with no edit. A bound this
//! service applies ITSELF does not: the page size a listing cuts at, the limit a published
//! sentence spells out and the length a label is read as an identifier up to are written out in
//! `src/state`, and the suites that drive them write the same numbers out again. A REFRESHED
//! snapshot that moves one of those bounds leaves every one of those copies compiling, passing
//! and wrong — the service would then refuse a request AWS serves, or serve one AWS refuses —
//! which is what the rows below catch.
//!
//! So each row reads its bound out of the snapshot at run time and then drives the operation at
//! that bound and one past it, over HTTP through the same `MultiServiceRouter` the emulator
//! serves with. The rows differ along the KIND of bound (a list's length, a string's length, a
//! map's length, an integer's range), along the END of it (minimum and maximum), and along the
//! operation and plane that applies it (the instance listings, the attribute listing, both v1
//! metric endpoints, the v2 metric endpoint, the queue plane).

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    FILTERS_V2_MAXIMUM, FILTERS_V2_MINIMUM, GET_METRIC_DATA_DEFAULT_PAGE_SIZE, GROUPINGS_MAXIMUM,
    GROUPINGS_V2_MAXIMUM, INSTANCE_ID_MAX_LENGTH,
    LIST_ATTACHED_FILES_CONFIGURATIONS_DEFAULT_PAGE_SIZE, LIST_CONTACT_FLOWS_DEFAULT_PAGE_SIZE,
    LIST_HOURS_OF_OPERATIONS_DEFAULT_PAGE_SIZE, LIST_INSTANCES_DEFAULT_PAGE_SIZE,
    LIST_INSTANCES_MAX_RESULTS_MAX, LIST_INSTANCES_MAX_RESULTS_MIN,
    LIST_INSTANCE_ATTRIBUTES_DEFAULT_PAGE_SIZE, LIST_INSTANCE_ATTRIBUTES_MAX_RESULTS_MIN,
    LIST_INSTANCE_STORAGE_CONFIGS_DEFAULT_PAGE_SIZE,
    LIST_INTEGRATION_ASSOCIATIONS_DEFAULT_PAGE_SIZE, LIST_QUEUES_DEFAULT_PAGE_SIZE,
    LIST_TEST_CASE_EXECUTIONS_DEFAULT_PAGE_SIZE, MAX_RESULT_100_MAXIMUM, MAX_RESULT_100_MINIMUM,
    QUEUE_NAME_MAX_LENGTH, QUEUE_NAME_MIN_LENGTH, SEARCH_AVAILABLE_PHONE_NUMBERS_DEFAULT_PAGE_SIZE,
    TAGS_PER_RESOURCE_MAXIMUM,
};

use super::harness::{connect_managed, Answer, Connect};

/// The published model snapshot this crate is generated from, embedded at compile time so every
/// bound below is taken from the model rather than from a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-connect-amazonconnectservice.json"
));

/// The namespace this model declares its shapes under, which a shape is addressed by.
const NAMESPACE: &str = "com.amazonaws.connect";

/// The parsed snapshot.
fn snapshot() -> Value {
    serde_json::from_str(SNAPSHOT).expect("the model snapshot parses")
}

/// One END of one modelled constraint: which trait carries it, and which of its two ends.
#[derive(Debug, Clone, Copy)]
enum Bound {
    /// `@length` min — of a string, a list or a map.
    LengthMinimum,
    /// `@length` max.
    LengthMaximum,
    /// `@range` min — of a number.
    RangeMinimum,
    /// `@range` max.
    RangeMaximum,
}

impl Bound {
    /// The trait that carries this bound, as the snapshot spells its id.
    fn declared_by(self) -> &'static str {
        match self {
            Bound::LengthMinimum | Bound::LengthMaximum => "smithy.api#length",
            Bound::RangeMinimum | Bound::RangeMaximum => "smithy.api#range",
        }
    }

    /// The member of that trait this bound is, as the snapshot spells it.
    fn end(self) -> &'static str {
        match self {
            Bound::LengthMinimum | Bound::RangeMinimum => "min",
            Bound::LengthMaximum | Bound::RangeMaximum => "max",
        }
    }
}

/// The value `shape`'s own `bound` carries in the snapshot. The constraint traits of this model
/// sit on the SHAPE a member targets rather than on the member, so one lookup serves every
/// member that targets it.
fn declared(model: &Value, shape: &str, bound: Bound) -> i64 {
    let shape_id = format!("{NAMESPACE}#{shape}");
    model["shapes"][shape_id.as_str()]["traits"][bound.declared_by()][bound.end()]
        .as_i64()
        .unwrap_or_else(|| panic!("{shape} declares a {bound:?} in the snapshot"))
}

/// The same bound as a count, for a row that builds a value of that size.
fn declared_count(model: &Value, shape: &str, bound: Bound) -> usize {
    usize::try_from(declared(model, shape, bound))
        .unwrap_or_else(|_| panic!("{shape}'s {bound:?} is a count"))
}

/// The same bound as a page size on the wire, for a row that sends it as `maxResults`.
fn declared_page_size(model: &Value, shape: &str, bound: Bound) -> i32 {
    i32::try_from(declared(model, shape, bound))
        .unwrap_or_else(|_| panic!("{shape}'s {bound:?} fits the page-size member's type"))
}

/// A count this service publishes, as the integer a snapshot bound is read as.
fn published(count: usize) -> i64 {
    i64::try_from(count).expect("a published count fits the snapshot's integer")
}

/// The values `shape`'s enum declares: each member's own `@enumValue`, which is what travels on
/// the wire.
fn enum_values(model: &Value, shape: &str) -> Vec<String> {
    let shape_id = format!("{NAMESPACE}#{shape}");
    model["shapes"][shape_id.as_str()]["members"]
        .as_object()
        .unwrap_or_else(|| panic!("{shape} declares members in the snapshot"))
        .values()
        .map(|member| {
            member["traits"]["smithy.api#enumValue"]
                .as_str()
                .unwrap_or_else(|| panic!("{shape}'s members each declare an @enumValue"))
                .to_string()
        })
        .collect()
}

/// The documentation `member` of `shape` carries in the snapshot: a default a member states in
/// prose rather than as a bound is read from here.
fn member_documentation(model: &Value, shape: &str, member: &str) -> String {
    let shape_id = format!("{NAMESPACE}#{shape}");
    model["shapes"][shape_id.as_str()]["members"][member]["traits"]["smithy.api#documentation"]
        .as_str()
        .unwrap_or_else(|| panic!("{shape}${member} is documented in the snapshot"))
        .to_string()
}

/// The `Message` member of an answered error — the member name this model declares the text of a
/// failure under for the operations this suite drives.
fn message_of(body: &Value) -> String {
    body["Message"].as_str().unwrap_or_default().to_string()
}

/// The modelled 400s the operations below answer a refused value with.
const INVALID_REQUEST_SHAPE: &str = "InvalidRequestException";
/// See [`INVALID_REQUEST_SHAPE`].
const INVALID_PARAMETER_SHAPE: &str = "InvalidParameterException";
/// The modelled 404 an instance-addressing operation answers an identifier this account was
/// never given with.
const RESOURCE_NOT_FOUND_SHAPE: &str = "ResourceNotFoundException";

/// The sentence this service answers an identifier this account was never given with, written
/// out here so the suite pins the text itself.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// The sentence the instance plane answers a label longer than the identifier's modelled maximum
/// with — entirely fixed text, so it quotes neither the label nor the bound.
const INSTANCE_ID_NOT_VALID: &str = "Instance id is not valid";

/// The sentence the v2 metric endpoint states for its own grouping limit: fixed text with no
/// variable part, so the bound it is about is not spelled in it.
const TOO_MANY_GROUPINGS_V2: &str = "You exceeded the maximum of groupings allowed.";

/// The sentence the v2 metric endpoint states for a filter list outside its modelled bound.
const INVALID_FILTER_LIST: &str = "Request does not contain a valid list of filters";

/// The sentence a listing of the instance plane states for a page size below its member's
/// modelled minimum, which spells that minimum out.
fn page_size_below_minimum(minimum: i32) -> String {
    format!("Invalid MaxResults. MaxResults should have minimum value of {minimum}.")
}

/// An instant a metric window is bounded by: epoch seconds, the form restJson1 puts a modelled
/// `Timestamp` on the wire in. Fixed, because no row here is about the window.
const WINDOW_START: i64 = 1_700_000_000;
/// See [`WINDOW_START`].
const WINDOW_END: i64 = 1_700_003_600;

/// An identifier of the form this service mints that names nothing, for the filter values a
/// metric request carries and the hours of operation a created queue points at.
const ABSENT_ID: &str = "11111111-2222-3333-4444-555555555555";

/// `ListInstances`: `GET /instance` with whatever query string a row sends.
async fn instances(connect: &Connect, query: &str) -> Answer {
    connect
        .send_answer("GET", &format!("/instance{query}"), None)
        .await
}

/// `ListInstanceAttributes`: `GET /instance/{InstanceId}/attributes` with a row's query string.
async fn attributes(connect: &Connect, instance_id: &str, query: &str) -> Answer {
    connect
        .send_answer(
            "GET",
            &format!("/instance/{instance_id}/attributes{query}"),
            None,
        )
        .await
}

/// `count` distinct `FilterKey`s, so a row's only departure from a request this endpoint serves
/// is the LENGTH of the list.
fn filter_keys(count: usize) -> Vec<String> {
    (0..count).map(|slot| format!("FILTER_KEY_{slot}")).collect()
}

/// A complete `GetMetricDataV2` body carrying one filter per key in `keys`, plus `groupings` when
/// a row is about them.
fn metric_data_v2_body(keys: &[String], groupings: Option<&[String]>) -> Value {
    let filters: Vec<Value> = keys
        .iter()
        .map(|key| json!({ "FilterKey": key, "FilterValues": [ABSENT_ID] }))
        .collect();
    let mut body = json!({
        "ResourceArn": format!("arn:aws:connect:us-east-1:123456789012:instance/{ABSENT_ID}"),
        "StartTime": WINDOW_START,
        "EndTime": WINDOW_END,
        "Filters": filters,
        "Metrics": [{ "Name": "CONTACTS_HANDLED" }],
    });
    if let Some(groupings) = groupings {
        body["Groupings"] = json!(groupings);
    }
    body
}

/// RULE, stated over every bound this crate restates: the number the service publishes is the
/// one the snapshot declares for that shape.
///
/// The rows span the kinds of constraint a model states and both ends of each — the `@range` of
/// the four page-size shapes this service's listings target, the `@length` of a string an
/// identifier and a name are read up to, of the three lists a metric request carries, and of the
/// tag map a resource holds.
#[test]
fn every_published_limit_is_the_snapshots_own_bound() {
    let model = snapshot();

    // (case, the shape whose bound it is, which end, the number this service publishes).
    let rows: Vec<(&str, &str, Bound, i64)> = vec![
        (
            "the page the instance listing builds",
            "MaxResult10",
            Bound::RangeMaximum,
            published(LIST_INSTANCES_DEFAULT_PAGE_SIZE),
        ),
        (
            "the page size the instance listing admits, at its maximum",
            "MaxResult10",
            Bound::RangeMaximum,
            i64::from(LIST_INSTANCES_MAX_RESULTS_MAX),
        ),
        (
            "the page size the instance listing admits, at its minimum",
            "MaxResult10",
            Bound::RangeMinimum,
            i64::from(LIST_INSTANCES_MAX_RESULTS_MIN),
        ),
        (
            "the page the storage-config listing builds",
            "MaxResult10",
            Bound::RangeMaximum,
            published(LIST_INSTANCE_STORAGE_CONFIGS_DEFAULT_PAGE_SIZE),
        ),
        (
            "the page the available-number search builds",
            "MaxResult10",
            Bound::RangeMaximum,
            published(SEARCH_AVAILABLE_PHONE_NUMBERS_DEFAULT_PAGE_SIZE),
        ),
        (
            "the page the attribute listing builds",
            "MaxResult7",
            Bound::RangeMaximum,
            published(LIST_INSTANCE_ATTRIBUTES_DEFAULT_PAGE_SIZE),
        ),
        (
            "the page size the attribute listing admits, at its minimum",
            "MaxResult7",
            Bound::RangeMinimum,
            i64::from(LIST_INSTANCE_ATTRIBUTES_MAX_RESULTS_MIN),
        ),
        (
            "the page size the newer plane admits, at its minimum",
            "MaxResult100",
            Bound::RangeMinimum,
            i64::from(MAX_RESULT_100_MINIMUM),
        ),
        (
            "the page size the newer plane admits, at its maximum",
            "MaxResult100",
            Bound::RangeMaximum,
            i64::from(MAX_RESULT_100_MAXIMUM),
        ),
        (
            "the page the historical metric report builds",
            "MaxResult100",
            Bound::RangeMaximum,
            published(GET_METRIC_DATA_DEFAULT_PAGE_SIZE),
        ),
        (
            "the page the test-case-execution listing builds",
            "MaxResult100",
            Bound::RangeMaximum,
            published(LIST_TEST_CASE_EXECUTIONS_DEFAULT_PAGE_SIZE),
        ),
        (
            "the page the integration-association listing builds",
            "MaxResult100",
            Bound::RangeMaximum,
            published(LIST_INTEGRATION_ASSOCIATIONS_DEFAULT_PAGE_SIZE),
        ),
        (
            "the page the queue listing builds",
            "MaxResult1000",
            Bound::RangeMaximum,
            published(LIST_QUEUES_DEFAULT_PAGE_SIZE),
        ),
        (
            "the instance identifier a label may carry",
            "InstanceId",
            Bound::LengthMaximum,
            published(INSTANCE_ID_MAX_LENGTH),
        ),
        (
            "a queue name, at its minimum",
            "CommonNameLength127",
            Bound::LengthMinimum,
            published(QUEUE_NAME_MIN_LENGTH),
        ),
        (
            "a queue name, at its maximum",
            "CommonNameLength127",
            Bound::LengthMaximum,
            published(QUEUE_NAME_MAX_LENGTH),
        ),
        (
            "the dimensions a v1 metric request may aggregate by",
            "Groupings",
            Bound::LengthMaximum,
            published(GROUPINGS_MAXIMUM),
        ),
        (
            "the dimensions the v2 metric endpoint may aggregate by",
            "GroupingsV2",
            Bound::LengthMaximum,
            published(GROUPINGS_V2_MAXIMUM),
        ),
        (
            "the filter list the v2 endpoint narrows by, at its minimum",
            "FiltersV2List",
            Bound::LengthMinimum,
            published(FILTERS_V2_MINIMUM),
        ),
        (
            "the filter list the v2 endpoint narrows by, at its maximum",
            "FiltersV2List",
            Bound::LengthMaximum,
            published(FILTERS_V2_MAXIMUM),
        ),
        (
            "the tag map a resource carries",
            "TagMap",
            Bound::LengthMaximum,
            published(TAGS_PER_RESOURCE_MAXIMUM),
        ),
    ];

    for (case, shape, bound, stated) in rows {
        let actual = declared(&model, shape, bound);
        assert_eq!(
            stated, actual,
            "case {case:?}: this service publishes {stated}, while the snapshot declares \
             {shape}'s {bound:?} as {actual}"
        );
    }
}

/// RULE, for a default a page-size member states in PROSE rather than as a bound: the size the
/// listing pages at is the one its own member documents.
///
/// Three operations of three different path spaces document the same default, and each is read
/// out of that member's own documentation in the snapshot.
#[test]
fn every_documented_page_default_is_the_one_its_member_states() {
    let model = snapshot();

    for (case, shape, stated) in [
        (
            "the flow listing",
            "ListContactFlowsRequest",
            LIST_CONTACT_FLOWS_DEFAULT_PAGE_SIZE,
        ),
        (
            "the hours-of-operation listing",
            "ListHoursOfOperationsRequest",
            LIST_HOURS_OF_OPERATIONS_DEFAULT_PAGE_SIZE,
        ),
        (
            "the attached-files-configuration listing",
            "ListAttachedFilesConfigurationsRequest",
            LIST_ATTACHED_FILES_CONFIGURATIONS_DEFAULT_PAGE_SIZE,
        ),
    ] {
        let documented = member_documentation(&model, shape, "MaxResults");
        let sentence = format!("default MaxResult size is {stated}");
        assert!(
            documented.contains(&sentence),
            "case {case:?}: expected {shape}$MaxResults to state {sentence:?}, got {documented:?}"
        );
    }
}

/// RULE, end to end on an integer `@range`: the page the instance listing builds is the
/// snapshot's own maximum for its page-size member, a page size past that maximum is served with
/// a page cut to it, and one below the minimum is refused in this service's own sentence quoting
/// that minimum.
#[tokio::test]
async fn the_instance_listing_pages_at_the_snapshots_own_range() {
    let model = snapshot();
    let maximum = declared_count(&model, "MaxResult10", Bound::RangeMaximum);
    let minimum = declared_page_size(&model, "MaxResult10", Bound::RangeMinimum);
    let connect = Connect::new();

    // One instance more than a page holds, so the cut is observable at the bound the snapshot
    // declares rather than at the end of the population.
    for index in 0..=maximum {
        connect
            .create_instance(connect_managed(&format!("paged{index}")))
            .await;
    }

    // (case, the query string a row sends, the number of summaries its page must hold).
    let served: Vec<(String, String, usize)> = vec![
        ("no page size at all".to_string(), String::new(), maximum),
        (
            format!("the maximum the snapshot declares ({maximum})"),
            format!("?maxResults={maximum}"),
            maximum,
        ),
        (
            format!("one past that maximum ({})", maximum + 1),
            format!("?maxResults={}", maximum + 1),
            maximum,
        ),
        (
            format!("the minimum the snapshot declares ({minimum})"),
            format!("?maxResults={minimum}"),
            usize::try_from(minimum).expect("the minimum is a count"),
        ),
    ];

    for (case, query, want) in served {
        let answer = instances(&connect, &query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        let page = answer.body["InstanceSummaryList"].as_array().unwrap_or_else(|| {
            panic!("case {case:?}: expected a summary list, got {}", answer.body)
        });
        assert_eq!(
            page.len(),
            want,
            "case {case:?}: expected a page of {want}, got {}",
            page.len()
        );
        assert!(
            answer.body["NextToken"].is_string(),
            "case {case:?}: a page short of the last instance carries a NextToken, got {}",
            answer.body
        );
    }

    // The scan resumes where the page the snapshot's maximum cut ended: the one instance left.
    let first = instances(&connect, "").await;
    let token = first.body["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("the first page carries a NextToken, got {}", first.body))
        .to_string();
    let second = instances(&connect, &format!("?nextToken={token}")).await;
    let rest = second.body["InstanceSummaryList"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a summary list, got {}", second.body));
    assert_eq!(
        rest.len(),
        1,
        "case the page after the snapshot's maximum: expected the one instance left, got {}",
        second.body
    );
    assert!(
        second.body["NextToken"].is_null(),
        "case the last page: expected no NextToken, got {}",
        second.body
    );

    // Below the minimum the snapshot declares: this service's own sentence, which spells that
    // minimum out.
    let refused = instances(&connect, &format!("?maxResults={}", minimum - 1)).await;
    let sentence = page_size_below_minimum(minimum);
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, INVALID_REQUEST_SHAPE),
        "case one below the snapshot's minimum: expected HTTP 400 {INVALID_REQUEST_SHAPE}, got \
         {} {}",
        refused.status,
        refused.body
    );
    assert_eq!(
        message_of(&refused.body),
        sentence,
        "case one below the snapshot's minimum: expected {sentence:?}, got {}",
        refused.body
    );
}

/// RULE, the same `@range` rule on a DIFFERENT operation whose page-size member targets a
/// different shape: the attribute listing pages at that shape's own maximum, and states the same
/// sentence for a page size below its minimum.
#[tokio::test]
async fn the_attribute_listing_pages_at_the_snapshots_own_range() {
    let model = snapshot();
    let maximum = declared_count(&model, "MaxResult7", Bound::RangeMaximum);
    let minimum = declared_page_size(&model, "MaxResult7", Bound::RangeMinimum);
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("toggles")).await;

    let first = attributes(&connect, &instance_id, "").await;
    assert_eq!(
        first.status, 200,
        "case no page size at all: expected HTTP 200, got {} {}",
        first.status, first.body
    );
    let page = first.body["Attributes"]
        .as_array()
        .unwrap_or_else(|| panic!("expected an attribute list, got {}", first.body));
    assert_eq!(
        page.len(),
        maximum,
        "case no page size at all: expected the page the snapshot's maximum cuts ({maximum}), \
         got {}",
        page.len()
    );
    assert!(
        first.body["NextToken"].is_string(),
        "case no page size at all: an instance carries more toggles than one page holds, so the \
         page carries a NextToken, got {}",
        first.body
    );

    let refused = attributes(
        &connect,
        &instance_id,
        &format!("?maxResults={}", minimum - 1),
    )
    .await;
    let sentence = page_size_below_minimum(minimum);
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, INVALID_REQUEST_SHAPE),
        "case one below the snapshot's minimum: expected HTTP 400 {INVALID_REQUEST_SHAPE}, got \
         {} {}",
        refused.status,
        refused.body
    );
    assert_eq!(
        message_of(&refused.body),
        sentence,
        "case one below the snapshot's minimum: expected {sentence:?}, got {}",
        refused.body
    );
}

/// RULE, end to end on a list `@length`: the grouping limit each metric plane publishes is the
/// maximum the snapshot declares for the list that plane's `Groupings` member targets — a list AT
/// that maximum is not refused by the limit at all, and one past it is the plane's own sentence.
///
/// The rows differ along the plane (both v1 endpoints and the v2 endpoint), which gives two
/// different bounds and two different sentences for the one rule.
#[tokio::test]
async fn the_grouping_limits_are_the_snapshots_own_list_bounds() {
    let model = snapshot();
    let v1_maximum = declared_count(&model, "Groupings", Bound::LengthMaximum);
    let v2_maximum = declared_count(&model, "GroupingsV2", Bound::LengthMaximum);
    assert!(
        v2_maximum > v1_maximum,
        "case the two bounds: the snapshot gives the v2 endpoint the larger list, got \
         v1={v1_maximum} v2={v2_maximum}"
    );

    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("groupings")).await;
    let values = enum_values(&model, "Grouping");
    assert!(
        values.len() > v1_maximum,
        "case the v1 rows: the snapshot's Grouping set has enough values for a list one past the \
         bound, got {values:?}"
    );
    let v1_sentence = format!("You can specify a maximum of {v1_maximum} groupings.");

    for (row, count, refused) in [
        ("at the maximum the snapshot declares", v1_maximum, false),
        ("one past that maximum", v1_maximum + 1, true),
    ] {
        let groupings: Vec<&str> = values.iter().take(count).map(String::as_str).collect();
        let current = connect
            .send_answer(
                "POST",
                &format!("/metrics/current/{instance_id}"),
                Some(json!({
                    "Filters": { "Queues": [ABSENT_ID] },
                    "CurrentMetrics": [{ "Name": "AGENTS_ONLINE", "Unit": "COUNT" }],
                    "Groupings": groupings,
                })),
            )
            .await;
        let historical = connect
            .send_answer(
                "POST",
                &format!("/metrics/historical/{instance_id}"),
                Some(json!({
                    "StartTime": WINDOW_START,
                    "EndTime": WINDOW_END,
                    "Filters": { "Queues": [ABSENT_ID] },
                    "HistoricalMetrics": [
                        { "Name": "CONTACTS_HANDLED", "Statistic": "SUM", "Unit": "COUNT" }
                    ],
                    "Groupings": groupings,
                })),
            )
            .await;
        for (plane, answer) in [("real-time", current), ("historical", historical)] {
            let case = format!("the {plane} endpoint with {count} groupings, {row}");
            if !refused {
                assert_ne!(
                    message_of(&answer.body),
                    v1_sentence,
                    "case {case:?}: a list at the snapshot's maximum is not refused by the limit, \
                     got {} {}",
                    answer.status,
                    answer.body
                );
                continue;
            }
            assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (400, INVALID_PARAMETER_SHAPE),
                "case {case:?}: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, got {} {}",
                answer.status,
                answer.body
            );
            assert_eq!(
                message_of(&answer.body),
                v1_sentence,
                "case {case:?}: expected {v1_sentence:?}, got {}",
                answer.body
            );
        }
    }

    for (row, count, refused) in [
        ("at the maximum the snapshot declares", v2_maximum, false),
        ("one past that maximum", v2_maximum + 1, true),
    ] {
        // `GroupingV2` is an unconstrained string, so a row names as many distinct dimensions as
        // its count asks for.
        let groupings: Vec<String> = (0..count).map(|slot| format!("GROUPING_{slot}")).collect();
        let body = metric_data_v2_body(&filter_keys(1), Some(&groupings));
        let answer = connect.send_answer("POST", "/metrics/data", Some(body)).await;
        let case = format!("the v2 endpoint with {count} groupings, {row}");
        if !refused {
            assert_ne!(
                message_of(&answer.body),
                TOO_MANY_GROUPINGS_V2,
                "case {case:?}: a list at the snapshot's maximum is not refused by the limit, got \
                 {} {}",
                answer.status,
                answer.body
            );
            continue;
        }
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, INVALID_PARAMETER_SHAPE),
            "case {case:?}: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            message_of(&answer.body),
            TOO_MANY_GROUPINGS_V2,
            "case {case:?}: expected {TOO_MANY_GROUPINGS_V2:?}, got {}",
            answer.body
        );
    }
}

/// RULE, both ends of a list `@length`: the filter list the v2 metric endpoint narrows by is held
/// to the bounds the snapshot declares for it — a list at either end is not refused by that rule,
/// and one outside either end is the endpoint's own sentence for the list.
#[tokio::test]
async fn the_filter_list_bounds_are_the_snapshots_own() {
    let model = snapshot();
    let minimum = declared_count(&model, "FiltersV2List", Bound::LengthMinimum);
    let maximum = declared_count(&model, "FiltersV2List", Bound::LengthMaximum);
    let connect = Connect::new();

    for (row, count, refused) in [
        ("at the minimum the snapshot declares", minimum, false),
        ("at the maximum the snapshot declares", maximum, false),
        ("one below that minimum", minimum - 1, true),
        ("one past that maximum", maximum + 1, true),
    ] {
        let body = metric_data_v2_body(&filter_keys(count), None);
        let answer = connect.send_answer("POST", "/metrics/data", Some(body)).await;
        let case = format!("{count} filters, {row}");
        if !refused {
            assert_ne!(
                message_of(&answer.body),
                INVALID_FILTER_LIST,
                "case {case:?}: a list inside the snapshot's bounds is not refused by them, got \
                 {} {}",
                answer.status,
                answer.body
            );
            continue;
        }
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, INVALID_REQUEST_SHAPE),
            "case {case:?}: expected HTTP 400 {INVALID_REQUEST_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            message_of(&answer.body),
            INVALID_FILTER_LIST,
            "case {case:?}: expected {INVALID_FILTER_LIST:?}, got {}",
            answer.body
        );
    }
}

/// RULE, end to end on a string `@length`: the length a path label is read as an instance
/// identifier up to is the maximum the snapshot declares for that identifier — a label AT that
/// maximum is resolved (and answered as the resource it names nothing of), and one past it is
/// refused as an identifier this service cannot read.
///
/// The rows differ along the operation, so the rule is not read off one handler's copy of the
/// bound: one addresses the instance itself, the other a set inside it.
#[tokio::test]
async fn the_instance_label_bound_is_the_snapshots_own_length() {
    let model = snapshot();
    let maximum = declared_count(&model, "InstanceId", Bound::LengthMaximum);
    let connect = Connect::new();

    for (operation, path) in [
        ("DescribeInstance", "/instance/{label}"),
        ("ListInstanceAttributes", "/instance/{label}/attributes"),
    ] {
        for (row, length, status, shape, sentence) in [
            (
                "a label of the maximum length the snapshot declares",
                maximum,
                404,
                RESOURCE_NOT_FOUND_SHAPE,
                RESOURCE_NOT_FOUND,
            ),
            (
                "one character past that maximum",
                maximum + 1,
                400,
                INVALID_REQUEST_SHAPE,
                INSTANCE_ID_NOT_VALID,
            ),
        ] {
            let label = "i".repeat(length);
            let answer = connect
                .send_answer("GET", &path.replace("{label}", &label), None)
                .await;
            let case = format!("{operation} with {row} ({length} characters)");
            assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (status, shape),
                "case {case:?}: expected HTTP {status} {shape}, got {} {} {}",
                answer.status,
                answer.error_code,
                answer.body
            );
            assert_eq!(
                message_of(&answer.body),
                sentence,
                "case {case:?}: expected {sentence:?}, got {}",
                answer.body
            );
            assert!(
                !answer.body.to_string().contains(&label),
                "case {case:?}: neither answer quotes the label back, got {}",
                answer.body
            );
        }
    }
}

/// RULE, a string `@length` the service publishes in a sentence: a queue name at the maximum the
/// snapshot declares is created and reads back as sent, and one character past it is refused in
/// the sentence that spells that maximum out.
#[tokio::test]
async fn the_queue_name_bound_is_the_snapshots_own_length() {
    let model = snapshot();
    let maximum = declared_count(&model, "CommonNameLength127", Bound::LengthMaximum);
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("queues")).await;

    let longest = "q".repeat(maximum);
    let created = connect
        .send_answer(
            "PUT",
            &format!("/queues/{instance_id}"),
            Some(json!({ "Name": longest, "HoursOfOperationId": ABSENT_ID })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case a name of the maximum length the snapshot declares ({maximum}): expected HTTP 200, \
         got {} {}",
        created.status, created.body
    );
    let queue_id = created.body["QueueId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateQueue answers a QueueId, got {}", created.body))
        .to_string();

    // Round trip: the name the create stored is the name the read reports, at that length.
    let read = connect
        .send_answer("GET", &format!("/queues/{instance_id}/{queue_id}"), None)
        .await;
    assert_eq!(
        read.status, 200,
        "case the read of the queue at the maximum: expected HTTP 200, got {} {}",
        read.status, read.body
    );
    assert_eq!(
        read.body["Queue"]["Name"].as_str(),
        Some(longest.as_str()),
        "case the read of the queue at the maximum: expected the stored name, got {}",
        read.body
    );

    let refused = connect
        .send_answer(
            "PUT",
            &format!("/queues/{instance_id}"),
            Some(json!({
                "Name": "q".repeat(maximum + 1),
                "HoursOfOperationId": ABSENT_ID,
            })),
        )
        .await;
    let sentence = format!("The value for QueueName must be less than or equal to {maximum}");
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, INVALID_PARAMETER_SHAPE),
        "case a name one character past the maximum: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, \
         got {} {}",
        refused.status,
        refused.body
    );
    assert_eq!(
        message_of(&refused.body),
        sentence,
        "case a name one character past the maximum: expected {sentence:?}, got {}",
        refused.body
    );
}
