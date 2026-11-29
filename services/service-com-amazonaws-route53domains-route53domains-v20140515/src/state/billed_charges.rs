// SPDX-License-Identifier: CC0-1.0

//! The charges this registrar puts on the account's Amazon Web Services bill.
//!
//! A registration and a restoration are PRICED operations: the registrar quotes
//! a fee for each out of the price list it publishes (the [`super::registry`]
//! rates, the same ones `ListPrices` reports), and that fee is charged to the
//! Amazon Web Services account the operation was served for. The BILL those
//! charges land on is the Billing service's record, not this registrar's — a
//! client reads them back through that service's Support charge reports, which
//! price an account-month's Support-eligible spend — so each priced operation
//! hands its fee to that store instead of keeping a second copy here, and the
//! two cannot disagree about what the account was charged.
//!
//! An operation this registrar quotes nothing for (an owner change, a contact
//! update) charges nothing, so it puts nothing on the bill.

use service_com_amazonaws_billing_awsbilling::state as billing;

/// The Amazon Web Services service a domain charge is billed under, as a bill's
/// per-service breakdown names one (the modelled
/// `BusinessSupportServiceSpend$contributingService`): the fees this registrar
/// quotes are Amazon Route 53 charges.
pub const BILLED_SERVICE_NAME: &str = "Amazon Route 53";

/// What a registration of `years` years under `tld` is charged, in the minor
/// units a bill holds an amount in.
///
/// A registration buys `years` registration years at the TLD's published yearly
/// rate ([`super::standard_registration_rate`]), so the fee is that rate for
/// each year bought — the amount `CheckDomainAvailability` quotes for one year,
/// multiplied out. Saturating, so no `DurationInYears` can overflow it.
pub fn registration_fee_minor(tld: &str, years: i32) -> i64 {
    billing::minor_units(super::standard_registration_rate(tld))
        .saturating_mul(i64::from(years.max(0)))
}

/// What a restoration under `tld` is charged, in those same minor units.
///
/// A restoration buys no registration year, so its fee is the TLD's own
/// restoration line item ([`super::restoration_fee`]) rather than a multiple of
/// its yearly rate.
pub fn restoration_fee_minor(tld: &str) -> i64 {
    billing::minor_units(super::restoration_fee(tld))
}

/// Put `amount_minor` on the account's Amazon Web Services bill, charged at
/// `at_millis`.
///
/// Answers whether the charge was recorded. An engine that carries no billing
/// store holds no bill to put it on, and a bill that cannot take the charge
/// refuses it there; neither is a failure of the operation that was charged,
/// whose own record — the registration — is this service's either way.
pub fn charge_to_the_account_bill<Eng: Send + Sync + 'static>(
    engine: &Eng,
    amount_minor: i64,
    at_millis: i64,
) -> bool {
    billing::record_usage_charge(
        engine,
        billing::UsageCharge {
            // This emulator serves ONE account, and it is the account every
            // request is signed by and every registration is held for.
            account_id: ::engine::emulator_account_id(),
            charged_at: billing::instant_from_millis(at_millis),
            contributing_service: BILLED_SERVICE_NAME,
            currency_code: super::CURRENCY_USD,
            amount_minor,
        },
    )
}
