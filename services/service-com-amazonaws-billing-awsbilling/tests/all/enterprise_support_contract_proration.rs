// SPDX-License-Identifier: CC0-1.0

//! `supportProrateStartDate` of `GetEnterpriseSupportContractDetails`, end to
//! end over the awsJson1_0 wire.
//!
//! RULE under test: the member is "the start date for accounts subscribed or
//! unsubscribed to Support billing during the billing month", so a billing month
//! reports the EARLIEST instant inside its billing period at which the Support
//! billing of an account the contract covers began or ended, and a month no
//! covered account's Support billing moved in is billed whole and reports no
//! instant at all. An account's Support billing inside the profile runs for as
//! long as it is linked to the payer account and subscribed to Enterprise
//! Support — the periods
//! `ComAmazonawsBillingAwsbillingState::enterprise_support_linked_accounts`
//! holds, which `ListEnterpriseSupportLinkedAccountCharges` reports — and an
//! account comes under that billing by joining the payer's organization, which
//! is AWS Organizations' own record of when it joined, read off that service's
//! store as the answer is composed.
//!
//! The rows below differ along everything the rule generalises over: which of
//! the three records moved, which direction it moved in (subscribed or
//! unsubscribed), where inside the billing period the change falls (its first
//! instant, inside it, its last instant, another month), how many accounts
//! moved, and whether the account that moved is one the contract covers at all.

use std::sync::Arc;

use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, EnterpriseSupportLinkedAccount, SupportTimePeriod,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state::DEFAULT_FEATURE_SET;
use service_com_amazonaws_organizations_awsorganizationsv20161128::ComAmazonawsOrganizationsAwsorganizationsv20161128State;

// The awsJson1_0 harness — a router over ONE shared engine, the call, and the
// billing months the contract suite reads — already exists for this operation,
// so this module reuses it rather than building a second one.
use crate::enterprise_support_contract_details::{
    add_family_account, details, emulator, instant, EARLIER_MONTH, MID_PAST_MONTH_SECS, PAST_MONTH,
    PAST_MONTH_END_SECS, PAST_MONTH_START_SECS,
};

/// A second 12-digit account, put in the consolidated billing family so the
/// contract covers it, and a third that is left outside the family.
const MEMBER_ACCOUNT_ID: &str = "123456789012";
const OUTSIDE_ACCOUNT_ID: &str = "210987654321";

/// Two further instants inside the requested billing month — three and twenty
/// days into it — so a change can fall before or after the one the contract
/// suite places ten days in.
const EARLY_IN_PAST_MONTH: u64 = PAST_MONTH_START_SECS + 3 * 86_400;
const LATE_IN_PAST_MONTH: u64 = PAST_MONTH_START_SECS + 20 * 86_400;

/// An instant inside the month BEFORE it (2024-02-15), for a change that
/// happened in another billing month.
const MID_EARLIER_MONTH: u64 = 1_707_955_200;

/// Record one account's linkage and Enterprise Support subscription periods, the
/// way this service's store holds them.
fn record_periods(
    engine: &Arc<engine::InMemoryEngine>,
    account_id: &str,
    linked: Vec<SupportTimePeriod>,
    subscribed: Vec<SupportTimePeriod>,
) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_enterprise_support_linked_account(
            EnterpriseSupportLinkedAccount::new(account_id)
                .linked_for(linked)
                .subscribed_for(subscribed),
        ),
        "case {account_id:?}: the account's recorded periods must be stored"
    );
}

/// Record, in the AWS Organizations store this engine holds, that the payer
/// account created its organization — and so came under the consolidated
/// billing of a family — at `joined_secs`.
///
/// The organization is recorded exactly as `Organizations:CreateOrganization`
/// records one, which holds the account that created it as a member, and the
/// joined timestamp that store keeps for it is then placed at the instant the
/// world wants, the way a client that created its organization at that instant
/// would have left it.
fn create_organization_at(engine: &Arc<engine::InMemoryEngine>, joined_secs: u64) {
    let organizations = engine.state::<ComAmazonawsOrganizationsAwsorganizationsv20161128State>();
    let mut organizations = organizations.lock();
    organizations.create_organization(DEFAULT_FEATURE_SET);
    let account = organizations
        .accounts
        .get_mut(caller_account_id())
        .expect("creating an organization records the account that created it");
    account.joined_timestamp = aws_smithy_types::DateTime::from_secs(
        i64::try_from(joined_secs).expect("an instant the modeled Timestamp carries"),
    );
}

/// A covered member account whose Enterprise Support subscription began at
/// `began_secs` and, when `ended_secs` is given, ended there.
fn subscribed_member(
    engine: &Arc<engine::InMemoryEngine>,
    began_secs: u64,
    ended_secs: Option<u64>,
) {
    add_family_account(engine, MEMBER_ACCOUNT_ID);
    let period = match ended_secs {
        Some(ended) => SupportTimePeriod::between(instant(began_secs), instant(ended)),
        None => SupportTimePeriod::from(instant(began_secs)),
    };
    record_periods(engine, MEMBER_ACCOUNT_ID, Vec::new(), vec![period]);
}

/// One row of the proration table: the world it puts the owning stores in, and
/// the instant [`PAST_MONTH`] is then prorated from — `None` for a month that is
/// billed whole.
struct Row {
    case: &'static str,
    world: fn(&Arc<engine::InMemoryEngine>),
    prorated_from: Option<u64>,
}

/// A month is prorated from the first instant inside it at which a covered
/// account's Support billing began or ended, whichever record moved.
#[tokio::test]
async fn reports_the_first_support_billing_change_inside_the_month() {
    let rows: &[Row] = &[
        Row {
            case: "a fresh emulator, where nothing has moved",
            world: |_engine| {},
            prorated_from: None,
        },
        Row {
            case: "the payer account joined its organization inside the month",
            world: |engine| create_organization_at(engine, MID_PAST_MONTH_SECS),
            prorated_from: Some(MID_PAST_MONTH_SECS),
        },
        Row {
            case: "the payer account joined at the first instant of the month",
            world: |engine| create_organization_at(engine, PAST_MONTH_START_SECS),
            prorated_from: None,
        },
        Row {
            case: "the payer account joined in an earlier month",
            world: |engine| create_organization_at(engine, MID_EARLIER_MONTH),
            prorated_from: None,
        },
        Row {
            case: "a covered account subscribed inside the month",
            world: |engine| subscribed_member(engine, LATE_IN_PAST_MONTH, None),
            prorated_from: Some(LATE_IN_PAST_MONTH),
        },
        Row {
            case: "a covered account unsubscribed inside the month",
            world: |engine| {
                subscribed_member(engine, MID_EARLIER_MONTH, Some(MID_PAST_MONTH_SECS))
            },
            prorated_from: Some(MID_PAST_MONTH_SECS),
        },
        Row {
            case: "a covered account subscribed before the month and still is",
            world: |engine| subscribed_member(engine, MID_EARLIER_MONTH, None),
            prorated_from: None,
        },
        Row {
            case: "a covered account unsubscribed when the month ended",
            world: |engine| subscribed_member(engine, MID_EARLIER_MONTH, Some(PAST_MONTH_END_SECS)),
            prorated_from: None,
        },
        Row {
            case: "a covered account was linked to the payer account inside the month",
            world: |engine| {
                add_family_account(engine, MEMBER_ACCOUNT_ID);
                record_periods(
                    engine,
                    MEMBER_ACCOUNT_ID,
                    vec![SupportTimePeriod::from(instant(EARLY_IN_PAST_MONTH))],
                    Vec::new(),
                );
            },
            prorated_from: Some(EARLY_IN_PAST_MONTH),
        },
        Row {
            case: "two covered accounts moved inside the month",
            world: |engine| {
                subscribed_member(engine, LATE_IN_PAST_MONTH, None);
                create_organization_at(engine, MID_PAST_MONTH_SECS);
            },
            // The member is a START date, so the earliest of the two.
            prorated_from: Some(MID_PAST_MONTH_SECS),
        },
        Row {
            case: "an account the contract does not cover subscribed inside the month",
            world: |engine| {
                record_periods(
                    engine,
                    OUTSIDE_ACCOUNT_ID,
                    Vec::new(),
                    vec![SupportTimePeriod::from(instant(MID_PAST_MONTH_SECS))],
                );
            },
            prorated_from: None,
        },
    ];

    for row in rows {
        let (router, engine) = emulator();
        (row.world)(&engine);

        let case = row.case;
        let (status, body) = details(&router, PAST_MONTH).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body}"
        );
        let reported = body["supportProrateStartDate"].as_f64();
        assert_eq!(
            reported,
            row.prorated_from.map(|secs| secs as f64),
            "case {case:?}: expected the month prorated from {:?}, got {reported:?} in {body}",
            row.prorated_from
        );
    }
}

/// A change prorates the month it falls in and no other month.
#[tokio::test]
async fn a_change_prorates_only_the_month_it_falls_in() {
    let (router, engine) = emulator();
    subscribed_member(&engine, MID_PAST_MONTH_SECS, None);

    for (case, month, prorated_from) in [
        (
            "the month the subscription began in",
            PAST_MONTH,
            Some(MID_PAST_MONTH_SECS),
        ),
        ("the month before it", EARLIER_MONTH, None),
    ] {
        let (status, body) = details(&router, month).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body}"
        );
        let reported = body["supportProrateStartDate"].as_f64();
        assert_eq!(
            reported,
            prorated_from.map(|secs| secs as f64),
            "case {case:?}: expected the month prorated from {prorated_from:?}, got {reported:?} \
             in {body}"
        );
    }
}

/// Reporting the instant changes nothing: a second read of the same month sees
/// exactly what the first did, and the recorded periods it was read off are
/// untouched.
#[tokio::test]
async fn reporting_the_proration_instant_writes_nothing() {
    let (router, engine) = emulator();
    subscribed_member(&engine, MID_PAST_MONTH_SECS, None);
    let before = {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let state = state.lock();
        state.enterprise_support_linked_accounts.clone()
    };

    let (first_status, first) = details(&router, PAST_MONTH).await;
    let (second_status, second) = details(&router, PAST_MONTH).await;
    assert_eq!(
        (first_status, second_status),
        (200, 200),
        "case \"two reads\": expected both reads answered, got {first} {second}"
    );
    assert_eq!(
        first, second,
        "case \"two reads\": expected a second read to see what the first did, got {first} \
         {second}"
    );
    let after = {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let state = state.lock();
        state.enterprise_support_linked_accounts.clone()
    };
    assert_eq!(
        after, before,
        "case \"two reads\": expected a read to persist nothing, got {after:?}"
    );
}
