// SPDX-License-Identifier: CC0-1.0

//! What `UpdateProvisionedLimit` ACCEPTS and what it REFUSES, driven through the
//! router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: `UpdateProvisionedLimit` "sets the provisioned limit for
//! a specific API category. The value must be between the default limit and your
//! account-level maximum limit in Service Quotas" (this service's model), so the
//! gate has three refusals and nothing else refuses a write.
//!
//! 1. A request whose rate is the rate this ACCOUNT has already provisioned for
//!    the identified limit sets nothing, and is refused `InvalidParameterException`
//!    with the one sentence that states that relation and carries no category, no
//!    rate and no bound. It is the state comparison that selects it, against the
//!    very value `GetProvisionedLimit` publishes, and not any particular integer —
//!    and it is decided before the account's quota is examined, so it is the answer
//!    whatever headroom the account has. A limit the account has provisioned nothing
//!    on is enforced at the rate the category includes without the account having
//!    asked for it, so the FIRST write of that rate provisions it and is accepted;
//!    only the write after it repeats a rate the account holds.
//! 2. A rate above the account's Service Quotas ceiling for the limit needs a quota
//!    increase, which is `ServiceQuotaExceededException` naming the rate asked for
//!    and the ceiling it passed. With no increase recorded that ceiling is the rate
//!    the limit includes, so even one step above it is refused that way.
//! 3. A rate below the rate the limit includes is under the floor of the range and
//!    is a malformed parameter, naming the rate asked for and that floor.
//!
//! Every refusal leaves the account where it stood, which an independent
//! `GetProvisionedLimit` is what checks after each one.
//!
//! The rows span what the rule generalises over: the limit (every API category this
//! account holds, whose included rates differ), where the accepted rate sits in the
//! account's range (its floor, one step above it, the midpoint, the ceiling), the
//! width of that range (none, and one a granted Service Quotas increase opened), and
//! how far past the ceiling a refused rate reaches.
//!
//! The harness — the router that holds the account's quota state, the two calls, the
//! rendering of a limit and the granted increase — is the one
//! `provisioned_limit_reapply.rs` already builds for these operations, and the three
//! refusal sentences are the ones `provisioned_limits.rs` words, both reached through
//! the test crate root rather than copied.

use serde_json::{json, Value};
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::log_delivery_configuration::{call, error_code, error_message};
use super::provisioned_limit_reapply::{
    definition, granted_increase, provision, read_back, rendered, router_and_engine, unprovisioned,
    FAR_PAST_ANY_CEILING, GRANTED_INCREASE,
};
use super::provisioned_limits::{
    above_ceiling_message, below_included_message, SAME_AS_PROVISIONED_MESSAGE,
};

/// The rate a limit reports in force, which is the value a client takes from a
/// read and the value the no-op refusal is decided against.
fn published_rate(case: &str, limit: &Value) -> i32 {
    let reported = limit
        .get("ProvisionedLimitValue")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: a limit must report a rate in force: {limit}"));
    i32::try_from(reported).unwrap_or_else(|_| panic!("case {case:?}: {reported} is a modelled rate"))
}

/// Assert that asking `category` for `requested` is refused 400 `code` with
/// `message`, and answer the limit an independent read reports afterwards.
async fn assert_refused(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    category: &cognito_idp::state::ApiCategory,
    requested: i32,
    code: &str,
    message: &str,
) -> Value {
    let (status, payload) = provision(router, category.name, requested).await;
    assert_eq!(
        (
            status,
            error_code(&payload),
            error_message(&payload).to_string()
        ),
        (400, code, message.to_string()),
        "case {case:?}: expected a 400 {code} {message:?}, got {status} with {payload}"
    );
    read_back(router, case, category.name).await
}

#[tokio::test]
async fn the_rate_the_account_provisioned_is_refused_and_every_other_rate_in_range_is_stored() {
    // Each cell provisions one rate, then asks for it again: the first write is
    // the one that provisions the rate, and the second repeats a rate the
    // account holds and is refused. The cells differ along where the rate sits
    // in the account's range and how wide that range is — the narrow one holds
    // the included rate alone, so the refusal is asserted on an account with no
    // headroom at all beside one with plenty.
    for increase in [0, GRANTED_INCREASE] {
        for category in cognito_idp::state::API_CATEGORIES {
            let ceiling = category.free_rate + increase;
            let mut rates = vec![("the floor of the range", category.free_rate)];
            if increase > 0 {
                rates.push(("one step above the floor", category.free_rate + 1));
                rates.push((
                    "the midpoint of the range",
                    (category.free_rate + ceiling) / 2,
                ));
                rates.push(("the account's ceiling", ceiling));
            }

            for (position, requested) in rates {
                // One account per cell, so the first write really is the first
                // this account makes for the limit.
                let (router, engine) = router_and_engine();
                if increase > 0 {
                    granted_increase(&engine, category, ceiling);
                }
                let case = format!(
                    "{} asked for {requested} ({position}, ceiling {ceiling})",
                    category.name
                );

                // The state before the first write: the limit reports the rate
                // the category includes, which the account has not asked for.
                let before = read_back(&router, &case, category.name).await;
                assert_eq!(
                    before,
                    unprovisioned(category),
                    "case {case:?}: a limit the account has provisioned nothing on reports the \
                     rate it includes, got {before}"
                );

                // The write that provisions the rate: accepted, and answered as
                // the limit it stored.
                let (status, answered) = provision(&router, category.name, requested).await;
                assert_eq!(
                    (status, answered.get("Limit")),
                    (200, Some(&rendered(category, requested))),
                    "case {case:?}: the write that provisions a rate in the account's range must \
                     answer the limit at that rate, got {status} with {answered}"
                );
                let published = read_back(&router, &case, category.name).await;
                assert_eq!(
                    published,
                    rendered(category, requested),
                    "case {case:?}: the read must publish the stored limit, got {published}"
                );

                // The repeat, decided against the value the read publishes
                // rather than against any particular integer.
                let in_force = published_rate(&case, &published);
                assert_eq!(
                    in_force, requested,
                    "case {case:?}: the rate the read publishes must be the one that was stored, \
                     got {in_force}"
                );
                let after = assert_refused(
                    &router,
                    &format!("{case}, asked for again"),
                    category,
                    in_force,
                    "InvalidParameterException",
                    SAME_AS_PROVISIONED_MESSAGE,
                )
                .await;
                assert_eq!(
                    after, published,
                    "case {case:?}: the refusal must store nothing, got {after}"
                );

                // The control: a NEIGHBOURING rate the account has not
                // provisioned is still an adjustment, so the refusal above is
                // about the value repeating the account's own rate and not about
                // the operation refusing every second write. Where the range
                // holds no other rate (the narrow one), the neighbour is past
                // the ceiling and is the quota refusal instead.
                let neighbour = requested + 1;
                let case = format!("{case}, then asked for {neighbour}");
                if neighbour <= ceiling {
                    let (status, answered) = provision(&router, category.name, neighbour).await;
                    assert_eq!(
                        (status, answered.get("Limit")),
                        (200, Some(&rendered(category, neighbour))),
                        "case {case:?}: a rate the account has not provisioned is stored, got \
                         {status} with {answered}"
                    );
                } else {
                    let after = assert_refused(
                        &router,
                        &case,
                        category,
                        neighbour,
                        "ServiceQuotaExceededException",
                        &above_ceiling_message(i64::from(neighbour), i64::from(ceiling)),
                    )
                    .await;
                    assert_eq!(
                        after, published,
                        "case {case:?}: the refusal must store nothing, got {after}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_rate_outside_the_accounts_range_is_refused_on_the_bound_it_missed() {
    // The two bounds of the range, measured on an account with no quota
    // increase recorded — where the ceiling IS the rate the limit includes, so
    // the first rate above the one in force is already past it. The rows differ
    // along how far past each bound the request reaches, and the limit is read
    // after each one.
    for category in cognito_idp::state::API_CATEGORIES {
        let (router, _engine) = router_and_engine();
        let case = format!("{} on an account with no increase", category.name);

        let before = read_back(&router, &case, category.name).await;
        let ceiling = published_rate(&case, &before);
        assert_eq!(
            ceiling, category.free_rate,
            "case {case:?}: with no increase recorded the ceiling is the included rate, got \
             {ceiling}"
        );

        let rows: Vec<(String, i32, &str, String)> = vec![
            (
                "one step past the ceiling".to_string(),
                ceiling + 1,
                "ServiceQuotaExceededException",
                above_ceiling_message(i64::from(ceiling + 1), i64::from(ceiling)),
            ),
            (
                "ten times the ceiling".to_string(),
                ceiling * 10,
                "ServiceQuotaExceededException",
                above_ceiling_message(i64::from(ceiling * 10), i64::from(ceiling)),
            ),
            (
                "a rate no account's quota reaches".to_string(),
                FAR_PAST_ANY_CEILING,
                "ServiceQuotaExceededException",
                above_ceiling_message(i64::from(FAR_PAST_ANY_CEILING), i64::from(ceiling)),
            ),
            (
                "one step under the included rate".to_string(),
                category.free_rate - 1,
                "InvalidParameterException",
                below_included_message(
                    i64::from(category.free_rate - 1),
                    i64::from(category.free_rate),
                ),
            ),
            (
                "no rate at all".to_string(),
                0,
                "InvalidParameterException",
                below_included_message(0, i64::from(category.free_rate)),
            ),
            (
                "the lowest rate the modelled integer holds".to_string(),
                i32::MIN,
                "InvalidParameterException",
                below_included_message(i64::from(i32::MIN), i64::from(category.free_rate)),
            ),
        ];

        for (position, requested, code, message) in rows {
            let case = format!("{} asked for {requested} ({position})", category.name);
            let after = assert_refused(&router, &case, category, requested, code, &message).await;
            assert_eq!(
                after, before,
                "case {case:?}: the refusal must store nothing, got {after}"
            );
        }
    }
}

#[tokio::test]
async fn a_definition_that_identifies_no_limit_is_refused_whatever_rate_it_asks_for() {
    // The gate above is reached only once the request's definition identifies a
    // limit, so a definition naming no limit of this service is refused on the
    // definition — whatever the rate it carries, including a rate the no-op
    // refusal and the quota refusal would each otherwise select. The rows are
    // the categories the service publishes no limit of.
    let (router, _engine) = router_and_engine();

    for category in ["UserDeletion", "usercreation", "UserCreation ", ""] {
        for (position, requested) in [
            ("a rate a published limit includes", 50),
            ("a rate no account's quota reaches", FAR_PAST_ANY_CEILING),
        ] {
            let case = format!("the category {category:?} asked for {requested} ({position})");
            let (status, payload) = call(
                &router,
                "UpdateProvisionedLimit",
                &json!({
                    "LimitDefinition": definition(category),
                    "RequestedLimitValue": requested,
                }),
            )
            .await;
            assert_eq!(
                (
                    status,
                    error_code(&payload),
                    error_message(&payload).to_string()
                ),
                (
                    400,
                    "InvalidParameterException",
                    format!("Unknown API_CATEGORY category: {category}")
                ),
                "case {case:?}: a definition that identifies no limit is refused on the \
                 definition, got {status} with {payload}"
            );
        }
    }
}
