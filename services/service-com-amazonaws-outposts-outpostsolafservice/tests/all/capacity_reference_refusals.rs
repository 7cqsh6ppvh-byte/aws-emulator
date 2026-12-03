// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for how the capacity routes REFUSE a reference they cannot
//! resolve, driven over the wire through the same front door as
//! [`crate::site_and_outpost_lifecycle`] (whose harness this suite reuses) and starting
//! its tasks through [`crate::capacity_task_lifecycle`]'s helpers.
//!
//! The rules under test, each stated once and then exercised over a SET of inputs:
//!
//! 1. A `CapacityTaskId` that names no task of the Outpost a request resolved is 404
//!    `NotFoundException` worded `CapacityTask <capacityTaskId> not found` — AWS's
//!    fixed text with the task id the request supplied as its only variable part — on
//!    every route that resolves one: the read, the cancel and the blocking-instances
//!    list.
//! 2. An Outpost identifier that resolves to no Outpost of the endpoint is 404
//!    `NotFoundException` worded the way the route that refused it words it: the
//!    capacity-task read and cancel state the sentence `No Outpost with
//!    outpostId=<the Outpost's own bare id>`, the capacity-task START states the bare
//!    echo `outpostId=<the identifier exactly as supplied>`, and the
//!    private-connectivity read names the Outpost by the ARN the identifier resolves
//!    to — the ARN supplied, or the one this endpoint mints for a bare id.
//! 3. `StartCapacityTask` resolves the resources the request NAMES before it judges
//!    the Outpost's own lifecycle precondition: an `OrderId` or an `AssetId` that
//!    resolves to nothing is the modelled 404 `NotFoundException` for that kind of
//!    resource even on an Outpost whose hardware is not in service, while a request
//!    whose references all resolve (or names none) is the modelled 400
//!    `ValidationException` about that status — and either way no task is created.
//!
//! The rows differ along what the rules generalise over: which operation refuses,
//! which identifier form names the Outpost (bare id, local ARN, an ARN of another
//! endpoint), why the reference resolves to nothing (never minted, or a resource of
//! another Outpost), which reference the request names (order, asset, both), whether
//! the call is a dry run, and the lifecycle status the Outpost holds.
//!
//! The member names and identifier patterns are the modelled ones, from
//! `smithy_query(query="operation",operation="StartCapacityTask,GetCapacityTask,
//! CancelCapacityTask,ListBlockingInstancesForCapacityTask,GetPrivateConnectivityConfig")`;
//! the texts themselves are AWS's own wording for this error class.

use serde_json::{json, Value};

use crate::capacity_task_lifecycle::{
    an_order, capacity_route, install, outpost, pool, task_route, ABSENT_ASSET_ID,
    ABSENT_CAPACITY_TASK_ID, ABSENT_ORDER_ID, INSTALLED,
};
use crate::site_and_outpost_lifecycle::{
    mark_outpost_active, query_value, segment, text, Outposts, ABSENT_OUTPOST_ID,
    OUTPOST_ARN_PREFIX,
};

/// The wire error code a reference that resolves to nothing arrives as:
/// `NotFoundException`, HTTP 404.
const NOT_FOUND_CODE: &str = "NotFoundException";

/// The wire error code a request the Outpost's state does not allow arrives as:
/// `ValidationException`, HTTP 400.
const VALIDATION_CODE: &str = "ValidationException";

/// The lifecycle status a registered Outpost holds until the hardware ordered for it
/// is in service, and the terminal one it holds once that hardware is installed.
const PENDING: &str = "PENDING";
/// See [`PENDING`].
const ACTIVE: &str = "ACTIVE";

/// A second `CapacityTaskId` of the modelled form `^cap-[a-f0-9]{17}$` that names no
/// task of this store, so rule 1 is read on more than one value.
const OTHER_ABSENT_CAPACITY_TASK_ID: &str = "cap-1a2b3c4d5e6f7a8b9";

/// An `AssetId` of the modelled `AssetIdInput` form (`^\d{10}$`) recorded as hardware
/// of ANOTHER Outpost, so a row can name hardware that exists without it being
/// hardware of the Outpost the task would run on.
const ELSEWHERE_ASSET_ID: &str = "2000000003";

/// An Outpost ARN of another partition, Region and account: a value the modelled
/// `OutpostIdentifier` / `OutpostId` pattern accepts, naming an Outpost of an endpoint
/// this one is not.
const FOREIGN_OUTPOST_ARN: &str =
    "arn:aws-cn:outposts:cn-north-1:123456789012:outpost/op-2222222222222222a";

/// AWS's text for a capacity task the Outpost a request resolved holds none of.
fn no_such_capacity_task(capacity_task_id: &str) -> String {
    format!("CapacityTask {capacity_task_id} not found")
}

/// AWS's text for an order no order of the Outpost in hand carries.
fn no_such_order(order_id: &str) -> String {
    format!("No such order for order id {order_id}")
}

/// AWS's text for an `AssetId` the Outpost's installed hardware does not carry.
fn no_such_asset(asset_id: &str) -> String {
    format!("No such asset id {asset_id} found.")
}

/// AWS's text for the Outpost of a capacity-task read or cancel route.
fn no_outpost_with(outpost_id: &str) -> String {
    format!("No Outpost with outpostId={outpost_id}")
}

/// AWS's text for the Outpost an identifier echo names: `outpostId=` and one value.
fn outpost_echo(value: &str) -> String {
    format!("outpostId={value}")
}

/// AWS's text for a capacity task asked of an Outpost whose hardware is not in
/// service: the Outpost named twice, with the status it holds.
fn lifecycle_refusal(outpost_id: &str, status: &str) -> String {
    format!(
        "Failed to create capacity task for {outpost_id}. Outpost should have LifeCycleStatus \
         being {ACTIVE}, but {outpost_id} has LifeCycleStatus {status}"
    )
}

/// The bare `op-…` id an Outpost identifier carries, in either modelled form.
fn bare_outpost_id(identifier: &str) -> &str {
    identifier.rsplit_once('/').map_or(identifier, |(_, id)| id)
}

/// The private-connectivity route of an Outpost, by either identifier form.
fn connectivity_route(identifier: &str) -> String {
    format!("/outposts/{}/privateConnectivity", segment(identifier))
}

/// The `CapacityTaskId`s `ListCapacityTasks` reports for one Outpost — empty for an
/// Outpost no task was ever created on.
async fn tasks_on(outposts: &Outposts, identifier: &str) -> Vec<String> {
    let listed = outposts
        .ok(
            "GET",
            &format!(
                "/capacity/tasks?OutpostIdentifierFilter={}",
                query_value(identifier)
            ),
            None,
        )
        .await;
    listed["CapacityTasks"]
        .as_array()
        .map(|tasks| {
            tasks
                .iter()
                .map(|task| text(task, "CapacityTaskId"))
                .collect()
        })
        .unwrap_or_default()
}

/// One refused call: what the row sent, and the whole answer the rule requires of it.
struct Refused<'a> {
    case: &'a str,
    method: &'a str,
    path: &'a str,
    body: Option<&'a Value>,
    status: u16,
    code: &'a str,
    message: &'a str,
}

/// Drive one call and assert its status, its wire error code and its whole `$.Message`.
async fn expect_refusal(outposts: &Outposts, refused: Refused<'_>) {
    let Refused {
        case,
        method,
        path,
        body,
        status,
        code,
        message,
    } = refused;
    let reply = outposts.call(method, path, body).await;
    assert_eq!(
        (reply.status, reply.error_code.as_str()),
        (status, code),
        "case {case:?}: expected {status} {code}, got {} {} {}",
        reply.status,
        reply.error_code,
        reply.body
    );
    let actual = text(&reply.body, "Message");
    assert_eq!(
        actual, message,
        "case {case:?}: expected $.Message {message:?}, got {actual:?}"
    );
}

/// Rule 1: every route that resolves a `CapacityTaskId` states AWS's capacity-task
/// sentence for an id that names no task of the Outpost it resolved.
#[tokio::test]
async fn a_capacity_task_that_resolves_to_nothing_states_the_capacity_task_sentence() {
    let outposts = Outposts::new();
    let outpost_id = outpost(&outposts, "task-wording").await;
    let outpost_arn = format!("{OUTPOST_ARN_PREFIX}{outpost_id}");
    let elsewhere = outpost(&outposts, "task-wording-elsewhere").await;
    let request = json!({ "InstancePools": [pool("m5.4xlarge", 1)] });
    // A task of the OTHER Outpost: an id this store really holds, which still names no
    // task of the Outpost the rows address.
    let task_elsewhere = text(
        &outposts
            .ok("POST", &capacity_route(&elsewhere), Some(&request))
            .await,
        "CapacityTaskId",
    );
    // The task of the Outpost in hand, which the control at the end reads back.
    let task_here = text(
        &outposts
            .ok("POST", &capacity_route(&outpost_id), Some(&request))
            .await,
        "CapacityTaskId",
    );

    for named_by in [outpost_id.clone(), outpost_arn.clone()] {
        for absent in [
            ABSENT_CAPACITY_TASK_ID.to_string(),
            OTHER_ABSENT_CAPACITY_TASK_ID.to_string(),
            task_elsewhere.clone(),
        ] {
            let task = task_route(&named_by, &absent);
            for (operation, method, path, body) in [
                ("GetCapacityTask", "GET", task.clone(), None),
                ("CancelCapacityTask", "POST", task.clone(), None),
                (
                    "ListBlockingInstancesForCapacityTask",
                    "GET",
                    format!("{task}/blockingInstances"),
                    None,
                ),
            ] {
                expect_refusal(
                    &outposts,
                    Refused {
                        case: &format!("{operation} for task {absent} under {named_by}"),
                        method,
                        path: &path,
                        body,
                        status: 404,
                        code: NOT_FOUND_CODE,
                        message: &no_such_capacity_task(&absent),
                    },
                )
                .await;
            }
        }
    }

    // The control: the task this Outpost DOES hold reads back 200 through the route
    // that refuses the ids above, so the wording is read off the store and not off the
    // shape of the request.
    let read = outposts
        .ok("GET", &task_route(&outpost_id, &task_here), None)
        .await;
    assert_eq!(
        text(&read, "CapacityTaskId"),
        task_here,
        "case \"GetCapacityTask on the stored task\": expected the task back, got {read}"
    );
}

/// Rule 2: an Outpost identifier that resolves to nothing is named the way the route
/// that refused it names it — the sentence on the capacity-task read and cancel, the
/// bare echo on the start, the resolved ARN on the private-connectivity read.
#[tokio::test]
async fn an_unresolvable_outpost_is_named_the_way_the_route_that_refused_it_names_it() {
    let outposts = Outposts::new();
    let absent_local_arn = format!("{OUTPOST_ARN_PREFIX}{ABSENT_OUTPOST_ID}");
    let request = json!({ "InstancePools": [pool("m5.4xlarge", 1)] });

    // (the identifier as supplied, the ARN it resolves to): a bare id names an Outpost
    // of the endpoint the request reached, so the ARN is this endpoint's own for that
    // id; an ARN already states the identity it names, whether this endpoint's or
    // another's.
    for (supplied, resolved) in [
        (ABSENT_OUTPOST_ID.to_string(), absent_local_arn.clone()),
        (absent_local_arn.clone(), absent_local_arn.clone()),
        (
            FOREIGN_OUTPOST_ARN.to_string(),
            FOREIGN_OUTPOST_ARN.to_string(),
        ),
    ] {
        let task = task_route(&supplied, ABSENT_CAPACITY_TASK_ID);
        let sentence = no_outpost_with(bare_outpost_id(&supplied));
        for (operation, method, path, body, expected) in [
            (
                "GetCapacityTask",
                "GET",
                task.clone(),
                None,
                sentence.clone(),
            ),
            (
                "CancelCapacityTask",
                "POST",
                task.clone(),
                None,
                sentence.clone(),
            ),
            (
                "ListBlockingInstancesForCapacityTask",
                "GET",
                format!("{task}/blockingInstances"),
                None,
                sentence.clone(),
            ),
            (
                "StartCapacityTask",
                "POST",
                capacity_route(&supplied),
                Some(request.clone()),
                outpost_echo(&supplied),
            ),
            (
                "GetPrivateConnectivityConfig",
                "GET",
                connectivity_route(&supplied),
                None,
                outpost_echo(&resolved),
            ),
        ] {
            expect_refusal(
                &outposts,
                Refused {
                    case: &format!("{operation} on {supplied}"),
                    method,
                    path: &path,
                    body: body.as_ref(),
                    status: 404,
                    code: NOT_FOUND_CODE,
                    message: &expected,
                },
            )
            .await;
        }
    }

    // The control: the Outpost this store DOES hold answers each of those routes about
    // itself, so the refusals above are about what the store holds.
    let outpost_id = outpost(&outposts, "outpost-wording").await;
    let started = outposts
        .ok("POST", &capacity_route(&outpost_id), Some(&request))
        .await;
    assert_eq!(
        text(&started, "OutpostId"),
        outpost_id,
        "case \"StartCapacityTask on the stored Outpost\": expected a task on it, got {started}"
    );
    let configured = outposts
        .ok("GET", &connectivity_route(&outpost_id), None)
        .await;
    assert!(
        configured.get("PrivateConnectivityConfig").is_some(),
        "case \"GetPrivateConnectivityConfig on the stored Outpost\": expected a \
         configuration, got {configured}"
    );
}

/// One row of rule 3: the references a `StartCapacityTask` names, and what the call is
/// answered with on an Outpost whose hardware is NOT in service.
struct Named {
    case: &'static str,
    /// The members added to the request beside `InstancePools`.
    references: fn(&Fixture) -> Value,
    /// The refusal the row expects: its status, its code and its whole message.
    expected: fn(&Fixture) -> (u16, &'static str, String),
}

/// The resources rule 3's rows name: one Outpost in hand whose hardware is not in
/// service, hardware and an order of its own, and the same of another Outpost.
struct Fixture {
    outpost_id: String,
    order_id: String,
    order_elsewhere: String,
}

/// The rows of rule 3, every one of them driven against an Outpost in [`PENDING`].
fn named_references() -> Vec<Named> {
    vec![
        Named {
            case: "no reference at all",
            references: |_| json!({}),
            expected: |fixture| {
                (
                    400,
                    VALIDATION_CODE,
                    lifecycle_refusal(&fixture.outpost_id, PENDING),
                )
            },
        },
        Named {
            case: "an OrderId no order of this store carries",
            references: |_| json!({ "OrderId": ABSENT_ORDER_ID }),
            expected: |_| (404, NOT_FOUND_CODE, no_such_order(ABSENT_ORDER_ID)),
        },
        Named {
            case: "an OrderId placed on another Outpost",
            references: |fixture| json!({ "OrderId": fixture.order_elsewhere }),
            expected: |fixture| {
                (
                    404,
                    NOT_FOUND_CODE,
                    no_such_order(&fixture.order_elsewhere),
                )
            },
        },
        Named {
            case: "an AssetId no Outpost of this store holds",
            references: |_| json!({ "AssetId": ABSENT_ASSET_ID }),
            expected: |_| (404, NOT_FOUND_CODE, no_such_asset(ABSENT_ASSET_ID)),
        },
        Named {
            case: "an AssetId installed on another Outpost",
            references: |_| json!({ "AssetId": ELSEWHERE_ASSET_ID }),
            expected: |_| (404, NOT_FOUND_CODE, no_such_asset(ELSEWHERE_ASSET_ID)),
        },
        Named {
            case: "an unresolvable OrderId beside an AssetId of this Outpost",
            references: |_| json!({ "OrderId": ABSENT_ORDER_ID, "AssetId": INSTALLED[0] }),
            expected: |_| (404, NOT_FOUND_CODE, no_such_order(ABSENT_ORDER_ID)),
        },
        Named {
            case: "an unresolvable AssetId beside an OrderId of this Outpost",
            references: |fixture| {
                json!({ "OrderId": fixture.order_id, "AssetId": ABSENT_ASSET_ID })
            },
            expected: |_| (404, NOT_FOUND_CODE, no_such_asset(ABSENT_ASSET_ID)),
        },
        Named {
            case: "two references that resolve to nothing, the order the coarser",
            references: |_| json!({ "OrderId": ABSENT_ORDER_ID, "AssetId": ABSENT_ASSET_ID }),
            expected: |_| (404, NOT_FOUND_CODE, no_such_order(ABSENT_ORDER_ID)),
        },
        Named {
            case: "references that both resolve",
            references: |fixture| json!({ "OrderId": fixture.order_id, "AssetId": INSTALLED[0] }),
            expected: |fixture| {
                (
                    400,
                    VALIDATION_CODE,
                    lifecycle_refusal(&fixture.outpost_id, PENDING),
                )
            },
        },
    ]
}

/// The two forms the defaulted `DryRun` member arrives in that reach a handler: a
/// request that plans the work only is still a request about resources, so rule 3
/// holds for both.
const DRY_RUNS: [(&str, bool); 2] = [("a real start", false), ("a dry run", true)];

/// Rule 3: the resources a `StartCapacityTask` names are resolved before the Outpost's
/// lifecycle precondition is judged, so an unresolvable reference is answered about
/// that reference and not about the Outpost's status — and no task is created either
/// way.
#[tokio::test]
async fn the_references_a_capacity_task_names_are_resolved_before_the_lifecycle_gate() {
    for row in named_references() {
        for (dry_run_case, dry_run) in DRY_RUNS {
            for named_by_arn in [false, true] {
                // A store of its own per row: what the call answers depends on what
                // this one Outpost and its neighbour hold.
                let outposts = Outposts::new();
                let (outpost_id, outpost_arn) = outposts.site_and_outpost("references").await;
                let (elsewhere, _) = outposts.site_and_outpost("references-elsewhere").await;
                install(&outposts, &outpost_id, &INSTALLED, row.case);
                install(&outposts, &elsewhere, &[ELSEWHERE_ASSET_ID], row.case);
                let fixture = Fixture {
                    outpost_id: outpost_id.clone(),
                    order_id: an_order(&outposts, &outpost_id).await,
                    order_elsewhere: an_order(&outposts, &elsewhere).await,
                };
                let identifier = match named_by_arn {
                    true => outpost_arn.clone(),
                    false => outpost_id.clone(),
                };
                let case = format!(
                    "{} ({dry_run_case}, named by {identifier})",
                    row.case
                );

                // The Outpost is where a create leaves it: the hardware ordered for it
                // is not in service, so it has not reached the terminal status.
                let held = text(&outposts.get_outpost(&outpost_id).await, "LifeCycleStatus");
                assert_eq!(
                    held, PENDING,
                    "case {case:?}: a just-created Outpost holds {PENDING}, got {held:?}"
                );

                let mut body = json!({
                    "InstancePools": [pool("m5.4xlarge", 1)],
                    "DryRun": dry_run,
                });
                if let (Some(members), Some(references)) =
                    (body.as_object_mut(), (row.references)(&fixture).as_object())
                {
                    for (member, value) in references {
                        members.insert(member.clone(), value.clone());
                    }
                }

                let (status, code, expected) = (row.expected)(&fixture);
                expect_refusal(
                    &outposts,
                    Refused {
                        case: &case,
                        method: "POST",
                        path: &capacity_route(&identifier),
                        body: Some(&body),
                        status,
                        code,
                        message: &expected,
                    },
                )
                .await;

                // Nothing was created and nothing moved: the Outpost is as it stood and
                // no capacity task was minted for it.
                assert_eq!(
                    text(&outposts.get_outpost(&outpost_id).await, "LifeCycleStatus"),
                    PENDING,
                    "case {case:?}: a refused start must leave the Outpost's status alone"
                );
                assert_eq!(
                    tasks_on(&outposts, &outpost_id).await,
                    Vec::<String>::new(),
                    "case {case:?}: a refused start must create no capacity task"
                );

                // The same request once the hardware IS in service: a row whose
                // references resolve is served, and a row naming one that does not is
                // refused about that reference exactly as before — the reference is
                // resolved whatever status the Outpost holds.
                mark_outpost_active(&outposts, &outpost_id);
                match status {
                    404 => {
                        expect_refusal(
                            &outposts,
                            Refused {
                                case: &format!("{case}, the Outpost now {ACTIVE}"),
                                method: "POST",
                                path: &capacity_route(&identifier),
                                body: Some(&body),
                                status: 404,
                                code: NOT_FOUND_CODE,
                                message: &expected,
                            },
                        )
                        .await;
                    }
                    _ => {
                        let served = outposts
                            .call("POST", &capacity_route(&identifier), Some(&body))
                            .await;
                        assert_eq!(
                            served.status, 200,
                            "case {case:?}: an {ACTIVE} Outpost takes the same request, got {} {}",
                            served.status, served.body
                        );
                    }
                }
            }
        }
    }
}
