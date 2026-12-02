// SPDX-License-Identifier: CC0-1.0

//! The ORDER a teardown asks the PROVIDERS of a stack's custom resources in, when the teardown
//! is the rollback CloudFormation drives itself after a resource's create failed.
//!
//! RULE: a teardown walks the stack's resources in reverse dependency order — a resource is
//! asked about only once every resource that depends on it is GONE — so CloudFormation publishes
//! a custom resource's `Delete` only after the `Delete` of each resource that depends on it has
//! been published AND answered. The relation is the template's own: what a resource's `DependsOn`
//! names, plus what an intrinsic reference inside its declaration resolves against. A removal the
//! provider has only been SENT is not a resource that is gone, so no `Delete` for anything the
//! resource depends on may be outstanding beside it.
//!
//! The rows differ along what the rule generalises over: how the edge is spelled (`DependsOn`
//! versus an intrinsic `Ref`), how the resource at the top failed (a provider answer past the
//! 4096-byte bound, which CloudFormation does not read, and a `FAILED` answer it does read), how
//! DEEP the relation goes (one edge, a chain of two) and how WIDE it is (one failed resource that
//! depends on two others, neither of which depends on the other).
//!
//! Every assertion drives the emulator through its own wire: the stack operations over
//! CloudFormation's awsQuery endpoint and each provider answer as the plain, unsigned HTTP `PUT`
//! to the published `ResponseURL`, through the sequence [`super::custom_resource_providers`]
//! spells once. The teardown is watched on the STORE alone — not one CloudFormation operation is
//! called from the moment the failing answer lands — because the requests a rollback publishes
//! are CloudFormation's own work and not something a client's next read performs. Each poll of
//! that watch re-asserts the invariant, so a `Delete` published too early is caught in the window
//! it is published in rather than only at one instant.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::provisioning::custom_resource;
use smithy_server_runtime::MultiServiceRouter;

use super::custom_resource_providers::{
    awaited_request_of_type, emulator, provider_token, put_response, settled,
};
use super::harness::{call, create_stack, member};
use super::stack_configuration_and_provider_limits::response_of_size;

/// The `ServiceTimeout` every declaration states: inside the documented 1-14400 range, so no
/// resource is refused before its provider is asked.
const SERVICE_TIMEOUT: &str = "120";

/// The `PhysicalResourceId` the provider mints for a resource whose create it answers.
fn minted(logical_id: &str) -> String {
    format!("{logical_id}-instance")
}

/// One declared resource of a row: its logical id and the two ways its declaration can depend
/// on another resource of the same template.
struct Declared {
    logical_id: &'static str,
    /// The logical ids its `DependsOn` names.
    depends_on: &'static [&'static str],
    /// The logical ids a `Ref` inside its properties resolves against.
    refers_to: &'static [&'static str],
}

/// One row: a template, the resource whose provider answer fails it, and the levels the teardown
/// has to take the stack down in.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The resources in declaration order.
    resources: &'static [Declared],
    /// The resource whose create the row fails.
    failing: &'static str,
    /// The document that resource's provider answers its `Create` with.
    answer: fn() -> Value,
    /// The teardown levels, outermost first: the failed resource, then the resources it depends
    /// on, then the ones those depend on. No `Delete` of a later level may be outstanding while
    /// one of an earlier level still is.
    levels: &'static [&'static [&'static str]],
}

/// A `Custom::Sized` resource that depends on nothing.
const fn root(logical_id: &'static str) -> Declared {
    Declared {
        logical_id,
        depends_on: &[],
        refers_to: &[],
    }
}

/// A document past the 4096-byte bound the response protocol sets, which CloudFormation does not
/// read at all — so the resource fails with its own diagnostic.
fn past_the_bound() -> Value {
    response_of_size(
        custom_resource::MAX_RESPONSE_BODY_BYTES + 1,
        custom_resource::SUCCESS,
        "unread-instance",
    )
}

/// A `FAILED` answer well inside that bound, which CloudFormation does read — so the resource
/// fails with the reason the provider stated. Either way the resource FAILED, which is all the
/// order of the teardown that failure owes turns on.
fn refused_by_the_provider() -> Value {
    json!({
        "Status": custom_resource::FAILED,
        "Reason": "the provisioner could not reach its backend",
        "PhysicalResourceId": "refused-instance",
    })
}

const ONE_EDGE: &[Row] = &[
    Row {
        case: "a DependsOn edge, failed by an answer past the bound",
        stack: "teardown-order-depends-unread",
        resources: &[
            root("Base"),
            Declared {
                logical_id: "Top",
                depends_on: &["Base"],
                refers_to: &[],
            },
        ],
        failing: "Top",
        answer: past_the_bound,
        levels: &[&["Top"], &["Base"]],
    },
    Row {
        case: "a DependsOn edge, failed by an answer CloudFormation reads",
        stack: "teardown-order-depends-failed",
        resources: &[
            root("Base"),
            Declared {
                logical_id: "Top",
                depends_on: &["Base"],
                refers_to: &[],
            },
        ],
        failing: "Top",
        answer: refused_by_the_provider,
        levels: &[&["Top"], &["Base"]],
    },
    Row {
        case: "an intrinsic Ref edge rather than a DependsOn",
        stack: "teardown-order-reference",
        resources: &[
            root("Base"),
            Declared {
                logical_id: "Top",
                depends_on: &[],
                refers_to: &["Base"],
            },
        ],
        failing: "Top",
        answer: refused_by_the_provider,
        levels: &[&["Top"], &["Base"]],
    },
];

const DEEPER_AND_WIDER: &[Row] = &[
    Row {
        case: "a chain of two edges, failed at the far end",
        stack: "teardown-order-chain",
        resources: &[
            root("Base"),
            Declared {
                logical_id: "Middle",
                depends_on: &["Base"],
                refers_to: &[],
            },
            Declared {
                logical_id: "Top",
                depends_on: &["Middle"],
                refers_to: &[],
            },
        ],
        failing: "Top",
        answer: past_the_bound,
        levels: &[&["Top"], &["Middle"], &["Base"]],
    },
    Row {
        case: "one failed resource depending on two others",
        stack: "teardown-order-fan-in",
        resources: &[
            root("Left"),
            root("Right"),
            Declared {
                logical_id: "Top",
                depends_on: &["Left"],
                refers_to: &["Right"],
            },
        ],
        failing: "Top",
        answer: refused_by_the_provider,
        levels: &[&["Top"], &["Left", "Right"]],
    },
];

/// How long one poll of the store waits before looking again, and how many times.
///
/// Generous on purpose: every wait below is for a CONDITION — a request to appear, a resource to
/// report a status — and the deadline is far longer than the windows the emulator drives a
/// landed answer's work in, so a request that is ever published is seen.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_ATTEMPTS: usize = 600;

/// A `DependsOn` edge and an intrinsic reference are the same relation, and a resource that
/// failed for a reason CloudFormation read is torn down in the same order as one whose answer it
/// would not read.
#[tokio::test]
async fn a_rollback_deletes_a_dependency_only_after_its_dependent_is_gone() {
    for row in ONE_EDGE {
        teardown_of(row).await;
    }
}

/// The same relation, walked one level at a time however deep or wide it is.
#[tokio::test]
async fn a_rollback_walks_a_chain_and_a_fan_in_one_level_at_a_time() {
    for row in DEEPER_AND_WIDER {
        teardown_of(row).await;
    }
}

/// Deploy one row, fail the resource it names, and watch the teardown the failure owes.
async fn teardown_of(row: &Row) {
    let case = row.case;
    let (router, engine) = emulator(case).await;
    let (status_code, created) = create_stack(&router, row.stack, &template(row), &[]).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected CreateStack to be accepted, got {status_code} with {created}"
    );

    // Every resource's `Create` is answered as it is published: the ones the failing resource
    // depends on with a physical id of the provider's own, and the failing one with the row's
    // document — which is published last, because its dependencies are created first.
    let stack_id = answer_every_create(&router, &engine, row).await;

    // From here to the end of the walk, NOT ONE CloudFormation operation is called: the requests
    // the rollback publishes are CloudFormation's own.
    for (depth, level) in row.levels.iter().enumerate() {
        let deeper: Vec<&str> = row.levels[depth + 1..]
            .iter()
            .flat_map(|level| level.iter().copied())
            .collect();
        answer_level(&router, &engine, row, &stack_id, level, &deeper).await;
    }

    // ...and the rollback the failure owes concludes, every resource having been taken down.
    let (status, body) = settled(&router, case, row.stack).await;
    assert_eq!(
        status, "ROLLBACK_COMPLETE",
        "case {case:?}: the failed resource must roll the stack back, got {status} with {body}"
    );
}

/// The template a row deploys: one `Custom::Sized` resource per declaration, each naming the
/// provider topic, with the row's `DependsOn` edges and a property per intrinsic reference.
fn template(row: &Row) -> String {
    let mut resources = serde_json::Map::new();
    for declared in row.resources {
        let mut properties = serde_json::Map::new();
        properties.insert(
            custom_resource::SERVICE_TOKEN.to_string(),
            json!(provider_token()),
        );
        properties.insert(
            custom_resource::SERVICE_TIMEOUT.to_string(),
            json!(SERVICE_TIMEOUT),
        );
        for referenced in declared.refers_to {
            properties.insert(format!("Uses{referenced}"), json!({ "Ref": referenced }));
        }
        let mut declaration = json!({
            "Type": "Custom::Sized",
            "Properties": Value::Object(properties),
        });
        if !declared.depends_on.is_empty() {
            declaration["DependsOn"] = json!(declared.depends_on);
        }
        resources.insert(declared.logical_id.to_string(), declaration);
    }
    json!({ "Resources": Value::Object(resources) }).to_string()
}

/// Answer the `Create` of every resource the row declares, and answer the stack's own id.
///
/// A resource is answered as its request appears, so the order is the emulator's own: a resource
/// whose declaration depends on another is not asked about until that one has answered.
async fn answer_every_create(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    row: &Row,
) -> String {
    let case = row.case;
    let mut answered: BTreeSet<&str> = BTreeSet::new();
    let mut stack_id = String::new();
    for _ in 0..POLL_ATTEMPTS {
        for declared in row.resources {
            let logical_id = declared.logical_id;
            if answered.contains(logical_id) {
                continue;
            }
            let Some((id, request, _)) = awaited_request_of_type(
                engine,
                row.stack,
                logical_id,
                custom_resource::request_type::CREATE,
            ) else {
                continue;
            };
            stack_id = id;
            let document = match logical_id == row.failing {
                true => (row.answer)(),
                false => json!({
                    "Status": custom_resource::SUCCESS,
                    "PhysicalResourceId": minted(logical_id),
                }),
            };
            let (status_code, body) = put_response(
                router,
                engine,
                &stack_id,
                logical_id,
                &request.request_id,
                &document,
            )
            .await;
            assert_eq!(
                status_code, 200,
                "case {case:?}: a provider's write is accepted either way, got {status_code} \
                 with {body}"
            );
            answered.insert(logical_id);
        }
        if answered.len() == row.resources.len() {
            return stack_id;
        }
        // A read is what makes a stack's clock-owed progress due, so the creates are polled for
        // the way a client waiting on the stack polls.
        let (status_code, body) =
            call(router, "DescribeStacks", &[member("StackName", row.stack)]).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected DescribeStacks to answer, got {status_code} with {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: only {answered:?} of {} resources were ever sent a Create",
        row.resources.len()
    );
}

/// Wait for the `Delete` of every resource of one teardown level and answer it, asserting at
/// every look that no `Delete` of a DEEPER level is outstanding while one of this level is.
async fn answer_level(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    row: &Row,
    stack_id: &str,
    level: &[&str],
    deeper: &[&str],
) {
    let case = row.case;
    let mut outstanding: Vec<&str> = level.to_vec();
    for _ in 0..POLL_ATTEMPTS {
        // The invariant, re-asserted on every look: this level is not gone yet, so nothing it
        // depends on may have been asked about.
        for dependency in deeper {
            let published = awaited_request_of_type(
                engine,
                row.stack,
                dependency,
                custom_resource::request_type::DELETE,
            );
            assert!(
                published.is_none(),
                "case {case:?}: no Delete for {dependency:?} may be published while \
                 {outstanding:?} is still being deleted, got {published:?}"
            );
        }
        let mut still_outstanding: Vec<&str> = Vec::new();
        for logical_id in outstanding {
            let Some((_, request, _)) = awaited_request_of_type(
                engine,
                row.stack,
                logical_id,
                custom_resource::request_type::DELETE,
            ) else {
                still_outstanding.push(logical_id);
                continue;
            };
            // A `Delete` names the physical resource it is about, which is the one the provider
            // answers under.
            let physical_resource_id = request
                .physical_resource_id
                .clone()
                .unwrap_or_else(|| minted(logical_id));
            let (status_code, body) = put_response(
                router,
                engine,
                stack_id,
                logical_id,
                &request.request_id,
                &json!({
                    "Status": custom_resource::SUCCESS,
                    "PhysicalResourceId": physical_resource_id,
                }),
            )
            .await;
            assert_eq!(
                status_code, 200,
                "case {case:?}: expected the answer to {logical_id:?}'s Delete to be accepted, \
                 got {status_code} with {body}"
            );
        }
        if still_outstanding.is_empty() {
            return;
        }
        outstanding = still_outstanding;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: no Delete was ever published for {outstanding:?} of {:?}",
        row.stack
    );
}
