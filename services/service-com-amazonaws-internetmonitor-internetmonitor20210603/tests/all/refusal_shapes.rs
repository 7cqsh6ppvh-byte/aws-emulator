// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the shapes this service refuses with, and the words it refuses in.
//!
//! Three rules are under test, each over a SET of inputs rather than one recorded request:
//!
//! 1. A request this service refuses for failing input validation — a value outside a
//!    constraint the model declares on an input member, an absent required member, or a
//!    documented per-resource limit no modelled constraint expresses — is answered with
//!    HTTP 400 and the error code `BadRequestException`, stating the class of the failure
//!    (`Invalid request body`). The modelled `ValidationException` shape is what an
//!    operation answers for a refusal of its OWN semantics, which the second family below
//!    pins so the two stay distinguishable — and one of those semantic refusals is the
//!    name a request URI ADDRESSES a monitor by, which the third family pins: a name
//!    carrying a character the modelled monitor-name pattern does not admit addresses no
//!    monitor, whatever the body is well-formed enough to ask for.
//! 2. A request whose addressed resource IS the monitor it names by name, for a monitor
//!    this account does not hold, is a not-found condition: HTTP 404
//!    `ResourceNotFoundException`, whose message is built from the caller's account and
//!    the monitor's own resource path.
//! 3. A `CreateMonitor` of a name that already exists is refused with
//!    `ConflictException` (409) worded from the request: it names the submitted
//!    `MonitorName`.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator binary
//! mounts, so the boundary validator, the handlers and the wire envelope are exercised
//! the way a client exercises them.
//!
//! The harness (`emulator`, `call`, `label`, `create_monitor`, `expected_arn`) lives in
//! `crate::monitor_lifecycle` and is reused here rather than copied.

use serde_json::{json, Value};
use service_com_amazonaws_internetmonitor_internetmonitor20210603::state::{
    invalid_resource_id_message, monitor_not_found_message, monitor_resource_path,
    INVALID_MONITOR_NAME_MESSAGE, INVALID_REQUEST_BODY_MESSAGE, MAX_TAGS_PER_MONITOR,
    MONITOR_STATE_INACTIVE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::monitor_lifecycle::{
    call, create_monitor, emulator, error_code, error_message, expected_arn, label, REGION,
};

/// `count` distinct tags, for the rows about how many tags one request may carry.
fn tag_map(count: usize) -> Value {
    Value::Object(
        (0..count)
            .map(|index| (format!("key-{index:04}"), json!(format!("value-{index}"))))
            .collect(),
    )
}

/// One refused request: how it is sent, and what the refusal must be.
struct RefusalCase {
    /// Names the row in every assertion message.
    case: String,
    /// HTTP method.
    method: &'static str,
    /// Request path.
    path: String,
    /// Request body, where the operation takes one.
    body: Option<Value>,
    /// The HTTP status the refusal must carry.
    status: u16,
    /// The error code the refusal must carry.
    code: &'static str,
    /// The message the refusal must carry.
    message: String,
}

/// Send `case` and assert its status, code and message.
async fn assert_refused(router: &MultiServiceRouter, case: RefusalCase) {
    let (status, body) = call(router, case.method, &case.path, case.body).await;
    assert_eq!(
        status, case.status,
        "case {:?}: expected {}, got {status} with {body}",
        case.case, case.status
    );
    assert_eq!(
        error_code(&body),
        case.code,
        "case {:?}: expected error code {}, got {body}",
        case.case,
        case.code
    );
    assert_eq!(
        error_message(&body),
        case.message,
        "case {:?}: expected message {:?}, got {body}",
        case.case,
        case.message
    );
}

// ---------------------------------------------------------------------------------------
// Rule 1: input validation is refused with BadRequestException
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn an_input_validation_failure_is_refused_with_bad_request_exception() {
    let router = emulator();
    let arn = create_monitor(&router, json!({ "MonitorName": "validated-monitor" })).await;
    let tags_path = format!("/tags/{}", label(&arn));
    let full_arn = create_monitor(
        &router,
        json!({ "MonitorName": "tag-full-monitor", "Tags": tag_map(MAX_TAGS_PER_MONITOR) }),
    )
    .await;
    let full_tags_path = format!("/tags/{}", label(&full_arn));

    // The rows span the class the rule generalises over: which operation is called, which
    // member is at fault, whether the value is numeric, a string, a map or absent
    // altogether, and whether the rule is one the model declares (so the boundary
    // validator refuses it) or one only the documentation states (so a handler does).
    // Every published bound comes from the model
    // (`smithy_query(query="operation",operation="CreateMonitor"|"TagResource")`):
    // TrafficPercentageToMonitor 1..100, MaxCityNetworksToMonitor 1..500000,
    // MonitorName len 1..255 pattern ^[a-zA-Z0-9_.-]+$, Tags 0..200 entries — and the
    // documented per-monitor maximum of 50 tags.
    let long_name = "n".repeat(256);
    let cases = vec![
        RefusalCase {
            case: "traffic percentage one below its minimum".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": "tp-under", "TrafficPercentageToMonitor": 0 })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "traffic percentage one past its maximum".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": "tp-over", "TrafficPercentageToMonitor": 101 })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "city-network maximum one below its minimum".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": "cn-under", "MaxCityNetworksToMonitor": 0 })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "city-network maximum one past its maximum".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(
                json!({ "MonitorName": "cn-over", "MaxCityNetworksToMonitor": 500_001 }),
            ),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "a name one past its maximum length".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": long_name })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "a name outside the published pattern".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": "not a valid name!" })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "the required name absent altogether".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "TrafficPercentageToMonitor": 15 })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "a create carrying one entry past the modelled tag-map length".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": "tag-map-over", "Tags": tag_map(201) })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "a create carrying one tag past the documented per-monitor maximum"
                .to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({
                "MonitorName": "tag-doc-over",
                "Tags": tag_map(MAX_TAGS_PER_MONITOR + 1),
            })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "a tagging call one entry past the modelled tag-map length".to_string(),
            method: "POST",
            path: tags_path.clone(),
            body: Some(json!({ "Tags": tag_map(201) })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "a merge past the documented per-monitor maximum".to_string(),
            method: "POST",
            path: full_tags_path,
            body: Some(json!({ "Tags": { "one-too-many": "v" } })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "an update carrying a traffic percentage past its maximum".to_string(),
            method: "PATCH",
            path: "/v20210603/Monitors/validated-monitor".to_string(),
            body: Some(json!({ "TrafficPercentageToMonitor": 101 })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
    ];

    for case in cases {
        assert_refused(&router, case).await;
    }

    // None of the refused creates stored anything, and the refused tagging calls left the
    // stored maps as they were.
    let (_, listed) = call(&router, "GET", "/v20210603/Monitors", None).await;
    let names: Vec<String> = listed["Monitors"]
        .as_array()
        .map(|monitors| {
            monitors
                .iter()
                .map(|monitor| monitor["MonitorName"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        names,
        vec![
            "tag-full-monitor".to_string(),
            "validated-monitor".to_string()
        ],
        "a refused create must store nothing, got {listed}"
    );
    let (_, tags) = call(&router, "GET", &tags_path, None).await;
    assert_eq!(
        tags["Tags"],
        json!({}),
        "a refused tagging call must leave the stored tags as they were, got {tags}"
    );
}

// ---------------------------------------------------------------------------------------
// Rule 1, the other family: an operation's own semantics still answer ValidationException
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_refusal_of_an_operations_own_semantics_still_answers_validation_exception() {
    let router = emulator();
    create_monitor(&router, json!({ "MonitorName": "semantic-monitor" })).await;

    // These rows are NOT input validation: each names a value the model accepts, which the
    // operation itself cannot serve. They keep the two refusal families distinguishable.
    let cases = vec![
        RefusalCase {
            case: "a Status UpdateMonitor does not accept".to_string(),
            method: "PATCH",
            path: "/v20210603/Monitors/semantic-monitor".to_string(),
            body: Some(json!({ "Status": "PENDING" })),
            status: 400,
            code: "ValidationException",
            message:
                "Status PENDING cannot be set with UpdateMonitor; accepted values are: ACTIVE, INACTIVE."
                    .to_string(),
        },
        RefusalCase {
            case: "a LinkedAccountId this monitoring account is not linked to".to_string(),
            method: "GET",
            path: "/v20210603/Monitors/semantic-monitor?LinkedAccountId=123456789012"
                .to_string(),
            body: None,
            status: 400,
            code: "ValidationException",
            message: "LinkedAccountId 123456789012 is not an account linked to this monitoring account."
                .to_string(),
        },
        RefusalCase {
            case: "a health event nothing recorded".to_string(),
            method: "GET",
            path: "/v20210603/Monitors/semantic-monitor/HealthEvents/AWS-event-0001"
                .to_string(),
            body: None,
            status: 400,
            code: "ValidationException",
            message: invalid_resource_id_message("health-event/semantic-monitor/AWS-event-0001"),
        },
    ];

    for case in cases {
        assert_refused(&router, case).await;
    }
}

// ---------------------------------------------------------------------------------------
// Rule 1, the third family: a monitor name the request URI ADDRESSES a monitor by, which
// carries a character the modelled monitor-name pattern does not admit, is refused with
// the modelled ValidationException
// ---------------------------------------------------------------------------------------

/// Every operation whose URI addresses a monitor by name: how it is sent, and the path
/// under `/v20210603/Monitors/{MonitorName}` it addresses that monitor through.
///
/// The set is the model's: every operation whose `http.uri` carries the `{MonitorName}`
/// label (`smithy_query(query="digest")`), which is every operation of this service except
/// `CreateMonitor` and `ListMonitors` (the collection), the two internet-event readers and
/// the tag plane (addressed by ARN). The `{QueryId}` and `{EventId}` labels below are names
/// nothing minted: what each row is about is the MONITOR the path addresses, which is read
/// before anything else the request carries is.
fn monitor_addressing_operations(name: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    let monitor = format!("/v20210603/Monitors/{}", label(name));
    vec![
        ("GetMonitor", "GET", monitor.clone(), None),
        (
            "UpdateMonitor",
            "PATCH",
            monitor.clone(),
            Some(json!({ "TrafficPercentageToMonitor": 5 })),
        ),
        ("DeleteMonitor", "DELETE", monitor.clone(), None),
        (
            "StartQuery",
            "POST",
            format!("{monitor}/Queries"),
            // A well-formed body, so what the row discriminates is the ADDRESS rather
            // than anything the body carries.
            Some(json!({
                "StartTime": "2024-01-01T00:00:00Z",
                "EndTime": "2024-01-01T01:00:00Z",
                "QueryType": "MEASUREMENTS",
            })),
        ),
        (
            "GetQueryStatus",
            "GET",
            format!("{monitor}/Queries/q-0001/Status"),
            None,
        ),
        (
            "GetQueryResults",
            "GET",
            format!("{monitor}/Queries/q-0001/Results"),
            None,
        ),
        (
            "StopQuery",
            "DELETE",
            format!("{monitor}/Queries/q-0001"),
            None,
        ),
        (
            "ListHealthEvents",
            "GET",
            format!("{monitor}/HealthEvents"),
            None,
        ),
        (
            "GetHealthEvent",
            "GET",
            format!("{monitor}/HealthEvents/AWS-event-0001"),
            None,
        ),
    ]
}

#[tokio::test]
async fn a_name_the_uri_addresses_a_monitor_by_outside_the_pattern_answers_validation_exception() {
    let router = emulator();
    create_monitor(&router, json!({ "MonitorName": "addressed-monitor" })).await;

    // The rows vary the name along what the rule generalises over: which character outside
    // the published pattern it carries (`^[a-zA-Z0-9_.-]+$`, from
    // `smithy_query(query="shape",shape="GetMonitorInput")`), where in the name it sits,
    // and whether a client has to percent-escape it to put it in a path segment at all.
    // None of them is the character the recorded request used alone.
    let names = vec![
        "addressed~monitor".to_string(),
        "addressed monitor".to_string(),
        "addressed:monitor".to_string(),
        "addressed/monitor".to_string(),
        "addressed+monitor".to_string(),
        "addressed*".to_string(),
        "*addressed".to_string(),
        "addressé".to_string(),
        "~".to_string(),
    ];

    for name in names {
        for (operation, method, path, body) in monitor_addressing_operations(&name) {
            assert_refused(
                &router,
                RefusalCase {
                    case: format!("{operation} addressing {name:?}"),
                    method,
                    path,
                    body,
                    status: 400,
                    code: "ValidationException",
                    message: INVALID_MONITOR_NAME_MESSAGE.to_string(),
                },
            )
            .await;
        }
    }

    // The refusal is of the ADDRESS, so it stored nothing and cancelled nothing: the
    // monitor that IS held is still readable and still holds every member it was created
    // with.
    let (status, held) = call(&router, "GET", "/v20210603/Monitors/addressed-monitor", None).await;
    assert_eq!(
        status, 200,
        "the held monitor: expected 200, got {status} with {held}"
    );
}

#[tokio::test]
async fn an_addressable_monitor_name_is_not_refused_as_unaddressable() {
    let router = emulator();
    create_monitor(&router, json!({ "MonitorName": "Held.Monitor_1-2" })).await;

    // Every character class the published pattern DOES admit, at both ends of the published
    // length range: each of these names addresses a monitor, so the operations that address
    // one answer in terms of THAT monitor — served, or refused naming its own resource path
    // — rather than with the character-set refusal.
    for name in [
        "never-created".to_string(),
        "Mixed_Name.0-9".to_string(),
        "x".to_string(),
        "m".repeat(255),
    ] {
        for (operation, method, path, body) in monitor_addressing_operations(&name) {
            let (status, answered) = call(&router, method, &path, body).await;
            assert_ne!(
                error_message(&answered),
                INVALID_MONITOR_NAME_MESSAGE,
                "case {operation} for {name:?}: an addressable name must not be refused as \
                 unaddressable, got {status} with {answered}"
            );
            assert!(
                status != 400 || error_code(&answered) != "BadRequestException",
                "case {operation} for {name:?}: an addressable name is no input-validation \
                 failure either, got {status} with {answered}"
            );
        }
    }

    // And the start of a query against the held monitor is still SERVED, so the check
    // refuses an address rather than standing between a well-formed call and its answer.
    let (status, started) = call(
        &router,
        "POST",
        "/v20210603/Monitors/Held.Monitor_1-2/Queries",
        Some(json!({
            "StartTime": "2024-01-01T00:00:00Z",
            "EndTime": "2024-01-01T01:00:00Z",
            "QueryType": "MEASUREMENTS",
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartQuery for an addressable monitor: expected 200, got {status} with {started}"
    );
    assert!(
        started["QueryId"].as_str().is_some_and(|id| !id.is_empty()),
        "StartQuery for an addressable monitor must mint a QueryId, got {started}"
    );
}

#[tokio::test]
async fn an_input_validation_failure_that_is_not_the_name_s_characters_keeps_the_body_refusal() {
    let router = emulator();

    // The two refusals stay distinct. A name outside the same pattern carried in the
    // request BODY is a value of the body (`CreateMonitor` is the one operation that
    // carries `MonitorName` there), and a name whose CHARACTERS the pattern admits but
    // whose length is outside the modelled bound fails a different constraint: both keep
    // the input-validation refusal, whichever member or operation they arrive on.
    let long_name = "m".repeat(256);
    let mut cases = vec![
        RefusalCase {
            case: "a name past the modelled maximum length, addressing a monitor".to_string(),
            method: "GET",
            path: format!("/v20210603/Monitors/{}", label(&long_name)),
            body: None,
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
        RefusalCase {
            case: "a create whose body name is past the modelled maximum length".to_string(),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": long_name })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        },
    ];
    for name in ["created~monitor", "created monitor", "created*"] {
        cases.push(RefusalCase {
            case: format!("a create whose body name carries {name:?}"),
            method: "POST",
            path: "/v20210603/Monitors".to_string(),
            body: Some(json!({ "MonitorName": name })),
            status: 400,
            code: "BadRequestException",
            message: INVALID_REQUEST_BODY_MESSAGE.to_string(),
        });
    }

    for case in cases {
        assert_refused(&router, case).await;
    }
}

// ---------------------------------------------------------------------------------------
// Rule 2: a monitor this account does not hold is a not-found condition
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_monitor_this_account_does_not_hold_is_refused_as_not_found() {
    let router = emulator();
    create_monitor(&router, json!({ "MonitorName": "Held-Monitor" })).await;

    // The rows vary the name the request asks for along what the rule generalises over:
    // a name nothing ever created, one that differs from a held name only in case, one
    // carrying each character class the published pattern allows, and one at the
    // published maximum length.
    let names = vec![
        "never-created".to_string(),
        "held-monitor".to_string(),
        "mixed_Name.0-9".to_string(),
        "m".repeat(255),
    ];

    for name in names {
        for (operation, method, body) in [
            ("GetMonitor", "GET", None),
            (
                "UpdateMonitor",
                "PATCH",
                Some(json!({ "TrafficPercentageToMonitor": 5 })),
            ),
        ] {
            assert_refused(
                &router,
                RefusalCase {
                    case: format!("{operation} for {name}"),
                    method,
                    path: format!("/v20210603/Monitors/{}", label(&name)),
                    body,
                    status: 404,
                    code: "ResourceNotFoundException",
                    message: monitor_not_found_message(&name),
                },
            )
            .await;
        }
    }

    // The monitor that IS held answers neither refusal.
    let (status, held) = call(&router, "GET", "/v20210603/Monitors/Held-Monitor", None).await;
    assert_eq!(
        status, 200,
        "the held monitor: expected 200, got {status} with {held}"
    );
}

#[tokio::test]
async fn a_deleted_monitor_is_refused_as_not_found_by_the_reader() {
    let router = emulator();
    let name = "deleted-monitor";
    create_monitor(&router, json!({ "MonitorName": name })).await;

    let (status, updated) = call(
        &router,
        "PATCH",
        &format!("/v20210603/Monitors/{name}"),
        Some(json!({ "Status": MONITOR_STATE_INACTIVE })),
    )
    .await;
    assert_eq!(
        status, 200,
        "deactivating: expected 200, got {status} with {updated}"
    );

    let (status, deleted) = call(
        &router,
        "DELETE",
        &format!("/v20210603/Monitors/{name}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "deleting: expected 200, got {status} with {deleted}"
    );

    // The delete is observable as an absence, and the absence is a not-found condition —
    // the one a cleanup or waiter loop terminates on.
    assert_refused(
        &router,
        RefusalCase {
            case: format!("GetMonitor after deleting {name}"),
            method: "GET",
            path: format!("/v20210603/Monitors/{name}"),
            body: None,
            status: 404,
            code: "ResourceNotFoundException",
            message: monitor_not_found_message(name),
        },
    )
    .await;

    // The not-found message names the monitor's own resource path, the same one its ARN
    // carries.
    assert!(
        expected_arn(REGION, name).ends_with(&monitor_resource_path(name)),
        "the resource path in the message must be the one the ARN carries, got {}",
        expected_arn(REGION, name)
    );
}

// ---------------------------------------------------------------------------------------
// Rule 3: a duplicate name conflicts, worded from the request
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_create_of_a_name_that_exists_conflicts_naming_that_name() {
    let router = emulator();

    // The rows vary the name along what the rule generalises over: its length and the
    // character classes the published pattern allows.
    let names = vec![
        "x".to_string(),
        "dup-monitor".to_string(),
        "Dup_Monitor.1-2".to_string(),
        "d".repeat(255),
    ];

    for name in names {
        create_monitor(&router, json!({ "MonitorName": name })).await;

        // A different client token (or none) for a name that exists conflicts, and the
        // message names the name the request submitted — never the one some other request
        // used.
        for (case, body) in [
            (
                "no client token",
                json!({ "MonitorName": name, "TrafficPercentageToMonitor": 90 }),
            ),
            (
                "a client token of its own",
                json!({ "MonitorName": name, "ClientToken": format!("token-{name}") }),
            ),
        ] {
            assert_refused(
                &router,
                RefusalCase {
                    case: format!("{case} for {name}"),
                    method: "POST",
                    path: "/v20210603/Monitors".to_string(),
                    body: Some(body),
                    status: 409,
                    code: "ConflictException",
                    message: format!("Monitor with name {name} already exists"),
                },
            )
            .await;
        }
    }
}
