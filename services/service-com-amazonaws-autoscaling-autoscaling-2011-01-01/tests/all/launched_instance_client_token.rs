// SPDX-License-Identifier: CC0-1.0

//! The idempotency token of a launch an Auto Scaling group made, as Amazon EC2 reports it for
//! the instance that launch placed.
//!
//! RULE under test: an instance of a group is launched by a request Amazon EC2 Auto Scaling
//! makes on the caller's behalf, and that request carries an idempotency token of its own, so
//! "the idempotency token you provided when you launched the instance"
//! (`Instance$ClientToken`) is a token Amazon EC2 reports for every such instance rather than
//! the empty value it renders for a launch that carried none. A token names ONE launch
//! ("unique, case-sensitive identifier … to ensure the idempotency of the request",
//! `RunInstancesRequest$ClientToken`, whose constraint is "maximum 64 ASCII characters"), so no
//! two instances of the account share one — and, being a fact of the launch, the same token is
//! reported by every later read of the instance.
//!
//! The table is the one `launched_instance_launch_attribution` holds the OTHER half of the
//! launch's attribution to — the requester the reservation names — so both halves are driven
//! over the same span of launch sources, capacity changes, instance counts and placements. The
//! instance a client launches for ITSELF, which carries no token of anybody's, is a case of
//! that suite.

use std::collections::BTreeSet;

use crate::launched_instance_launch_attribution::{
    attribution, launched_group_instances, rows,
};
use crate::support::emulator;

/// The longest `ClientToken` Amazon EC2 admits on a launch: "maximum 64 ASCII characters"
/// (`RunInstancesRequest$ClientToken`). Taken from that constraint rather than from the
/// implementation, so a token this service mints is held to what the member admits.
const MAX_CLIENT_TOKEN_CHARACTERS: usize = 64;

/// RULE: every instance a group launched reports a token of its own, within the member's own
/// bound, shared with no other launch of the account and unchanged by a later read.
#[tokio::test]
async fn an_instance_a_group_launched_reports_the_launch_s_idempotency_token() {
    // ONE account for the whole table, so the tokens of every launch it made are held to being
    // distinct from one another and not merely from their own group's.
    let (router, engine) = emulator();
    let rows = rows();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        for instance_id in launched_group_instances(&router, &engine, index, row).await {
            let (token, _) = attribution(&router, case, &instance_id).await;
            let token = token.unwrap_or_else(|| {
                panic!("case {case:?}: {instance_id} must report a client token, got no member")
            });
            assert!(
                !token.is_empty(),
                "case {case:?}: {instance_id} must report the launch's token, got {token:?}"
            );
            assert!(
                token.len() <= MAX_CLIENT_TOKEN_CHARACTERS && token.is_ascii(),
                "case {case:?}: {instance_id} reports a token outside what the member admits \
                 ({MAX_CLIENT_TOKEN_CHARACTERS} ASCII characters), got {token:?}"
            );
            assert!(
                seen.insert(token.clone()),
                "case {case:?}: {instance_id} reports a token another launch already holds, \
                 got {token:?}"
            );
            // A token is a fact of the launch, so reading the instance again reports the same
            // one: nothing about it is minted per read.
            let (again, _) = attribution(&router, case, &instance_id).await;
            assert_eq!(
                again.as_deref(),
                Some(token.as_str()),
                "case {case:?}: {instance_id} must report the same token on every read, got \
                 {again:?} after {token:?}"
            );
        }
    }

    assert_eq!(
        seen.len(),
        rows.iter().map(|row| row.capacity).sum::<usize>(),
        "every launch of the account must hold its own token, got {seen:?}"
    );
}
