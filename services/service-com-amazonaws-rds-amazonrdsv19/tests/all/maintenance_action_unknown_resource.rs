// SPDX-License-Identifier: CC0-1.0

//! That the `ApplyPendingMaintenanceAction` answer for an unresolvable `ResourceIdentifier`
//! depends on nothing but the value: not on what the store holds, and not on how often it is
//! asked.
//!
//! RULE: a value that resolves to no resource of this endpoint is refused as a PARAMETER VALUE —
//! `InvalidParameterValue` (HTTP 400) and `Unknown resource: ` followed by that value, whole —
//! whatever form the value takes, an ARN of this service naming a DB instance or a DB cluster of
//! the request's own Region and account included. Either way it is an answer that creates nothing,
//! and the SAME answer whether the account holds no resource at all or several. (The shapes the
//! class covers are the sibling suite `all/maintenance_action_absent_resource.rs`.)
//!
//! What this suite varies is everything AROUND the value: the store (empty, then holding
//! instances and a cluster), the repetition (the same call again, and again), and whether a
//! resolving value in the very same emulator is still served afterwards.
//!
//! Every call goes over the wire through the harness `db_instances.rs` keeps.
//!
//! Every call goes over the wire through the harness `db_instances.rs` keeps.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_subject_operations::create_available_cluster;
use crate::db_instances::{
    call, emulator, expect_error, expect_ok, text, texts, wait_for_settle, REGION,
};
// The rule's own suite owns the wording and the call; this one reads both from there so the
// sentence is stated in exactly one place.
use crate::maintenance_action_absent_resource::{
    apply, ACCOUNT, INVALID_PARAMETER_VALUE, UNKNOWN_RESOURCE,
};

/// The one value every refusal call below carries: a well-formed ARN of this account
/// and region naming a resource type that carries no maintenance action at all.
fn unresolvable() -> String {
    format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:emu-maint-steady-absent")
}

/// The identifier every absent-instance call below names, under the DB instance resource type.
const ABSENT_INSTANCE: &str = "emu-maint-steady-absent";

/// The DB instance ARN naming it, which resolves to no instance of this account.
fn absent_instance_arn() -> String {
    format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{ABSENT_INSTANCE}")
}

/// Assert the one refusal: its status, its code and its whole sentence.
async fn expect_unknown(router: &MultiServiceRouter, case: &str, resource: &str) {
    let body = expect_error(
        case,
        apply(router, resource).await,
        400,
        INVALID_PARAMETER_VALUE,
    );
    let message = text(&body, "Message");
    assert_eq!(
        message,
        format!("{UNKNOWN_RESOURCE}{resource}"),
        "case {case:?}: expected the refusal to echo {resource:?}, got {message:?}"
    );
}

/// Assert the answer a DB instance ARN of this endpoint that this store does not hold earns: the
/// same parameter refusal, echoing the ARN whole rather than the identifier inside it.
async fn expect_absent(router: &MultiServiceRouter, case: &str) {
    let arn = absent_instance_arn();
    let body = expect_error(case, apply(router, &arn).await, 400, INVALID_PARAMETER_VALUE);
    let message = text(&body, "Message");
    assert_eq!(
        message,
        format!("{UNKNOWN_RESOURCE}{arn}"),
        "case {case:?}: expected the refusal to echo the whole ARN {arn:?}, got {message:?}"
    );
    assert_ne!(
        message,
        format!("{UNKNOWN_RESOURCE}{ABSENT_INSTANCE}"),
        "case {case:?}: expected the whole ARN and not the identifier inside it, got {message:?}"
    );
}

#[tokio::test]
async fn the_answer_is_the_same_whatever_the_store_holds_and_however_often_it_is_asked() {
    let router = emulator();
    let absent = unresolvable();

    // An EMPTY store: nothing resolves, and the answer is already the one the value's kind
    // earns rather than a complaint about an account that holds nothing.
    expect_unknown(&router, "an empty store", &absent).await;
    expect_absent(&router, "an empty store").await;
    // Asked again, the same answers: a refused call leaves nothing behind that a later call
    // could resolve.
    expect_unknown(&router, "the same call a second time", &absent).await;
    expect_absent(&router, "the same call a second time").await;

    // Now the account holds resources — two DB instances and a DB cluster, none of them the
    // one the value names — and the answer does not move.
    for identifier in ["emu-maint-steady-one", "emu-maint-steady-two"] {
        expect_ok(
            identifier,
            call(
                &router,
                "CreateDBInstance",
                &[
                    ("DBInstanceIdentifier", identifier),
                    ("Engine", "postgres"),
                    ("DBInstanceClass", "db.t3.micro"),
                ],
            )
            .await,
        );
    }
    create_available_cluster(&router, "emu-maint-steady-cluster", "aurora-postgresql", &[]).await;
    wait_for_settle();

    expect_unknown(&router, "a store holding other resources", &absent).await;
    expect_unknown(&router, "that store, asked again", &absent).await;
    expect_absent(&router, "a store holding other resources").await;
    expect_absent(&router, "that store, asked again").await;

    // The answers created nothing: the account still holds exactly the two instances the
    // test created, and the identifier they named resolves to no DB instance.
    let page = expect_ok(
        "the instances the account holds",
        call(&router, "DescribeDBInstances", &[("", ""); 0]).await,
    );
    let mut stored = texts(&page, "DBInstanceIdentifier");
    stored.sort();
    assert_eq!(
        stored,
        vec![
            "emu-maint-steady-one".to_string(),
            "emu-maint-steady-two".to_string()
        ],
        "a refused maintenance action must store nothing, got {page}"
    );
    expect_error(
        "describe the instance the answers named",
        call(
            &router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", ABSENT_INSTANCE)],
        )
        .await,
        404,
        "DBInstanceNotFound",
    );

    // And a value that DOES resolve is served in the same emulator, so the answers above
    // are about the value and not about the call.
    let resolved = expect_ok(
        "a stored instance's own ARN",
        apply(
            &router,
            &format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:emu-maint-steady-one"),
        )
        .await,
    );
    assert_eq!(
        text(&resolved, "ResourceIdentifier"),
        format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:emu-maint-steady-one"),
        "expected the report to name the resolved resource, got {resolved}"
    );
}
