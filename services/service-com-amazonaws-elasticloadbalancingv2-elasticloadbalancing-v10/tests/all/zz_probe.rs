// SPDX-License-Identifier: CC0-1.0

//! The CONCURRENCY probe of this service's control plane: two writers racing for one
//! resource, where the resource is a load balancer's port.
//!
//! RULE: a load balancer holds at most one listener per port ("A listener with the specified
//! port already exists", `DuplicateListenerException`), so of two `CreateListener` calls in
//! flight at once for the same load balancer and port exactly ONE is served and the other is
//! refused with that error — and the store is left holding one listener on the port.
//!
//! It is its own suite because what it drives is two calls at once rather than a table of
//! requests: the rest of what the create refuses is tabled in
//! `all/control_plane_request_legality.rs`, whose harness this reuses so the two cannot drift
//! on how the load balancer and the target group under test are made.

use crate::control_plane_request_legality::{load_balancer, target_group, DUPLICATE_LISTENER};
use crate::provisioning_loop::{action, call, emulator, members, p};

#[tokio::test]
async fn of_two_creates_racing_on_one_port_exactly_one_wins_it() {
    let (router, _engine) = emulator();
    let group = target_group(&router, "race-tg").await;
    let lb = load_balancer(&router, "race-lb").await;

    let create = || {
        let mut form = action("CreateListener");
        form.push(p("LoadBalancerArn", &lb));
        form.push(p("Protocol", "HTTP"));
        form.push(p("Port", "80"));
        form.push(p("DefaultActions.member.1.Type", "forward"));
        form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
        form
    };
    // Both calls are in flight at once, over the one router: what decides the outcome is the
    // port-uniqueness test and the insert happening under one hold of the store.
    let (one, two) = (create(), create());
    let (first, second) = tokio::join!(call(&router, &one), call(&router, &two));

    let outcomes: Vec<(u16, String)> = [&first, &second]
        .iter()
        .map(|reply| (reply.status, reply.error_code()))
        .collect();
    let winners = outcomes.iter().filter(|(status, _)| *status == 200).count();
    assert_eq!(
        winners, 1,
        "case two concurrent creates on one port: expected exactly one winner, got \
         {outcomes:?}"
    );
    let loser = outcomes
        .iter()
        .find(|(status, _)| *status != 200)
        .expect("one of the two creates was refused");
    assert_eq!(
        (loser.0, loser.1.as_str()),
        (400, DUPLICATE_LISTENER),
        "case two concurrent creates on one port: expected the loser to be refused with \
         {DUPLICATE_LISTENER}, got {loser:?}"
    );

    // And the store holds exactly one listener on that port.
    let mut form = action("DescribeListeners");
    form.push(p("LoadBalancerArn", &lb));
    let listeners = call(&router, &form).await;
    assert_eq!(
        members(&listeners.body, "Listeners").len(),
        1,
        "case two concurrent creates on one port: exactly one listener must be stored, got {}",
        listeners.body
    );
}
