// SPDX-License-Identifier: CC0-1.0

//! Which LIMIT an account's provisioned rate — and the refusal that rate draws —
//! belongs to, driven through the router exactly as an SDK drives it (`POST /`
//! with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: `UpdateProvisionedLimit` "sets the provisioned limit for
//! a specific API category. The value must be between the default limit and your
//! account-level maximum limit in Service Quotas" (this service's model), and the
//! limit it sets is the one the request's `LimitDefinition` identifies — "the
//! class and attributes that identify a specific limit at the account level"
//! (`LimitDefinitionType`). So everything this operation decides is scoped to
//! THAT limit: the rate the account has provisioned, the Service Quotas ceiling
//! the rate is measured against, and the rate the limit reports in force. A rate
//! inside the range of the limit the request identifies is stored there, whatever
//! the account has provisioned for its other limits — and a request repeating the
//! rate THAT limit was provisioned at is refused for that limit alone, so
//! provisioning one limit neither blocks nor opens a write of another; and a
//! refusal stores nothing anywhere.
//!
//! That scope is what the suites beside this one do not measure: each of them
//! drives ONE limit per account, so none of them says whether writing one limit
//! makes another limit's reported rate unwritable — which is exactly the state a
//! client reconciling the whole account produces, since it reads and writes every
//! category in turn against one account.
//!
//! The rows span what the rule generalises over: the limit (every API category
//! this account holds, whose included rates differ), how many OTHER limits of the
//! same account were provisioned before it, which refusal is drawn (a rate past
//! its ceiling, a rate below the rate it includes), and which limit a granted
//! Service Quotas increase was granted for.
//! Every row reads EVERY limit of the account back, so a write or a refusal that
//! reached the wrong limit is named by the case it broke.
//!
//! The harness — the router that holds the account's quota state, the two calls,
//! the rendering of a limit and the granted increase — is the one
//! `provisioned_limit_reapply.rs` already builds for these operations, and the
//! refusal sentences are the ones `provisioned_limits.rs` words, both reached
//! through the test crate root rather than copied.

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    assert_refused_as_no_op, assert_stored, granted_increase, provision, rate_in_force, read_back,
    rendered, router_and_engine, unprovisioned, FAR_PAST_ANY_CEILING, GRANTED_INCREASE,
};
use super::provisioned_limits::{above_ceiling_message, below_included_message};

/// The rates this account has provisioned, limit by limit: a limit absent from
/// the list has been provisioned nothing, so it stands at the rate it includes.
type Provisioned<'a> = (&'a cognito_idp::state::ApiCategory, i32);

/// Assert that EVERY limit of this account reports what its own history put in
/// force: the rate a write stored for it, or the rate it includes while the
/// account has provisioned it nothing.
async fn assert_account(router: &MultiServiceRouter, case: &str, provisioned: &[Provisioned<'_>]) {
    for category in cognito_idp::state::API_CATEGORIES {
        let expected = provisioned
            .iter()
            .find(|(provisioned_category, _)| provisioned_category.name == category.name)
            .map_or_else(
                || unprovisioned(category),
                |(_, rate)| rendered(category, *rate),
            );
        let reported = read_back(router, case, category.name).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: the limit of {} must report {expected}, got {reported}",
            category.name
        );
    }
}

#[tokio::test]
async fn each_limit_answers_for_its_own_rate_on_an_account_holding_the_others() {
    // The apply a client reconciling the whole account runs: for each limit in
    // turn, read it and write back exactly the rate the read reported. The write
    // lands on the limit the request identifies, so each limit answers for its
    // own rate however many other
    // limits of this one account already hold one — the rows differ along how
    // many other limits have already been written when the write goes in.
    let (router, engine) = router_and_engine();
    // A granted Service Quotas increase opens every limit's range, so each limit
    // can be left holding a rate of its OWN, above the rate it includes and
    // different from every other limit's: a write or a refusal that reached the
    // wrong limit then changes a number the account-wide read reports.
    for category in cognito_idp::state::API_CATEGORIES {
        granted_increase(&engine, category, category.free_rate + GRANTED_INCREASE);
    }
    let mut provisioned: Vec<Provisioned<'_>> = Vec::new();

    for (index, category) in cognito_idp::state::API_CATEGORIES.iter().enumerate() {
        let case = format!(
            "{} written back with {} other limit(s) of this account provisioned",
            category.name,
            provisioned.len()
        );

        // Every limit stands where its own history left it.
        assert_account(&router, &case, &provisioned).await;

        let reported = read_back(&router, &case, category.name).await;
        let observed = rate_in_force(&case, &reported);
        assert_eq!(
            reported,
            unprovisioned(category),
            "case {case:?}: a limit this account has provisioned nothing on is enforced at the \
             rate it includes, got {reported}"
        );
        assert_eq!(
            observed, category.free_rate,
            "case {case:?}: the rate such a read reports in force is the one the limit includes, \
             got {observed}"
        );

        // The write the read's own answer asks for. The account has provisioned
        // nothing for THIS limit, so that write provisions the rate it reported
        // and reaches this limit alone, moving no other limit's rate, however
        // many others already hold one.
        assert_stored(&router, &case, category, observed).await;
        assert_account(
            &router,
            &format!("{case} (after the write-back was accepted)"),
            &provisioned,
        )
        .await;

        // And now that THIS limit holds the rate the account asked for,
        // repeating it is refused for this limit, while every other limit of the
        // account still stands where its own history left it.
        assert_refused_as_no_op(
            &router,
            &format!("{case} (the write-back repeated)"),
            category,
            observed,
            &rendered(category, observed),
        )
        .await;
        assert_account(
            &router,
            &format!("{case} (after the repeat was refused)"),
            &provisioned,
        )
        .await;

        // Leave this limit holding a rate no other limit of the account holds,
        // strictly above the rate it includes, so the account-wide reads above
        // compare distinct numbers rather than one default against another. That
        // write is an adjustment of this limit, so it is stored.
        let step = i32::try_from(index).expect("the published category count fits an i32") + 1;
        let distinct = observed + step;
        assert_stored(
            &router,
            &format!("{case} (left holding {distinct}, a rate of its own)"),
            category,
            distinct,
        )
        .await;
        provisioned.push((category, distinct));
    }

    assert_account(
        &router,
        "every limit of the account after each one was written",
        &provisioned,
    )
    .await;
}

#[tokio::test]
async fn a_refusal_on_one_limit_leaves_every_limit_of_the_account_where_it_stood() {
    // One account holding every one of its limits, so each call below is
    // measured against a state every other limit also has a rate in. Each limit
    // is first asked for the rate it already holds, which is refused as no
    // adjustment, and then for every other refusal this operation makes — a rate
    // past a limit's ceiling and a rate below the rate it includes — and each
    // call is followed by a read of the whole account.
    let (router, engine) = router_and_engine();
    // Each limit is left holding a rate of its own, above the rate it includes
    // and different from every other limit's, so a refusal that reached the wrong
    // limit changes a number the account-wide read reports.
    let provisioned: Vec<Provisioned<'_>> = cognito_idp::state::API_CATEGORIES
        .iter()
        .enumerate()
        .map(|(index, category)| {
            let step = i32::try_from(index).expect("the published category count fits an i32") + 1;
            (category, category.free_rate + step)
        })
        .collect();
    for (category, held) in &provisioned {
        let ceiling = granted_increase(&engine, category, category.free_rate + GRANTED_INCREASE);
        let case = format!("{} provisioned at {held} (ceiling {ceiling})", category.name);
        assert_stored(&router, &case, category, *held).await;
    }

    for (category, held) in &provisioned {
        let ceiling = category.free_rate + GRANTED_INCREASE;
        let below = category.free_rate - 1;

        // The rate THIS limit was provisioned at adjusts nothing, so asking for
        // it again is refused and every limit of the account — this one
        // included — still reports the rate its own history put in force.
        assert_refused_as_no_op(
            &router,
            &format!("{} asked for the rate it already holds", category.name),
            category,
            *held,
            &rendered(category, *held),
        )
        .await;
        assert_account(
            &router,
            &format!("{} after the rate it holds was written back", category.name),
            &provisioned,
        )
        .await;

        let rows = [
            (
                "a rate far past this limit's ceiling",
                FAR_PAST_ANY_CEILING,
                "ServiceQuotaExceededException",
                above_ceiling_message(i64::from(FAR_PAST_ANY_CEILING), i64::from(ceiling)),
            ),
            (
                "a rate below the rate this limit includes",
                below,
                "InvalidParameterException",
                below_included_message(i64::from(below), i64::from(category.free_rate)),
            ),
        ];

        for (position, requested, code, message) in rows {
            let case = format!("{} asked for {requested} ({position})", category.name);
            let (status, payload) = provision(&router, category.name, requested).await;
            assert_eq!(
                (
                    status,
                    error_code(&payload),
                    error_message(&payload).to_string()
                ),
                (400, code, message),
                "case {case:?}: the refusal is the one this limit's own state draws, got \
                 {status} with {payload}"
            );
            assert_account(&router, &case, &provisioned).await;
        }
    }
}

#[tokio::test]
async fn a_granted_increase_opens_the_range_of_the_limit_it_was_granted_for_only() {
    // The upper bound of the range is the account's Service Quotas ceiling FOR
    // THAT LIMIT, so an increase granted for one limit opens that limit's range
    // and no other's: the step above the rate it includes is stored there, while
    // the same step on every other limit of the same account is past that limit's
    // own ceiling and is a quota excess. The rows run over which limit the
    // increase was granted for.
    for raised in cognito_idp::state::API_CATEGORIES {
        let (router, engine) = router_and_engine();
        let case = format!("an increase granted for {} only", raised.name);
        let ceiling = granted_increase(&engine, raised, raised.free_rate + GRANTED_INCREASE);
        assert_eq!(
            ceiling,
            raised.free_rate + GRANTED_INCREASE,
            "case {case:?}: the granted increase must be the ceiling in force for {}, got \
             {ceiling}",
            raised.name
        );

        // The limit the increase was granted for takes a rate above the one it
        // includes, which is inside its range now.
        assert_stored(
            &router,
            &format!("{case} (the raised limit one step above its included rate)"),
            raised,
            raised.free_rate + 1,
        )
        .await;

        for other in cognito_idp::state::API_CATEGORIES
            .iter()
            .filter(|candidate| candidate.name != raised.name)
        {
            let requested = other.free_rate + 1;
            let case = format!("{case}, {} asked for {requested}", other.name);
            let (status, payload) = provision(&router, other.name, requested).await;
            assert_eq!(
                (
                    status,
                    error_code(&payload),
                    error_message(&payload).to_string()
                ),
                (
                    400,
                    "ServiceQuotaExceededException",
                    above_ceiling_message(i64::from(requested), i64::from(other.free_rate))
                ),
                "case {case:?}: a limit no increase was granted for keeps its own ceiling, got \
                 {status} with {payload}"
            );
            let after = read_back(&router, &case, other.name).await;
            assert_eq!(
                after,
                unprovisioned(other),
                "case {case:?}: a refused update must store nothing, got {after}"
            );
        }
    }
}
