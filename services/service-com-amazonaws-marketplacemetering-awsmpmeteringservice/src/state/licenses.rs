// SPDX-License-Identifier: CC0-1.0

//! The granted licenses a license-named metering request identifies its product by.
//!
//! `BatchMeterUsageRequest$ProductCode` documents two integration styles: the legacy
//! one, which names the product at the request level, and the Concurrent Agreements
//! one, where "the `LicenseArn` in each `UsageRecord` identifies both the product and
//! the specific agreement" and the caller is told NOT to send a `ProductCode` at all.
//! This module is what the second style resolves against.
//!
//! A license is granted out of band (a buyer's purchase), exactly like a registration
//! token, so it is seeded into state and NEVER created by a metering call: an ARN this
//! store does not hold names no license, and the records carrying it are refused with
//! `InvalidLicenseException` rather than metered against a product nobody granted.

use super::ComAmazonawsMarketplacemeteringAwsmpmeteringserviceState as MeteringState;

/// What a caller whose `LicenseArn`s cannot be metered against is told.
///
/// One text for the whole class, because every way a set of ARNs fails — unknown,
/// granted to another customer, outside its activation period, or naming more than one
/// product in a single request — leaves the caller the same thing to do.
pub const INVALID_LICENSE_MESSAGE: &str =
    "Provide valid, active LicenseArns for a single product and retry.";

/// One granted license: which product it entitles its buyer to, who that buyer is, and
/// the activation period usage may be reported inside.
#[derive(Debug, Clone, Default)]
pub struct License {
    /// The product the license grants, as its seller published it.
    pub product_code: String,
    /// The buyer's AWS account id — digits only, as `CustomerAWSAccountId`'s `^[0-9]+$`
    /// pattern requires. EMPTY for a license granted without one.
    pub customer_aws_account_id: String,
    /// The legacy `CustomerIdentifier` of the same buyer, EMPTY for a license granted
    /// to a new-style integration (which identifies the buyer by account id).
    pub customer_identifier: String,
    /// When the license's activation period began, in epoch seconds.
    pub active_from_secs: i64,
    /// When the activation period ends, in epoch seconds. `None` is a license that has
    /// not been given an end.
    pub active_until_secs: Option<i64>,
}

impl License {
    /// Whether this license was granted to `customer`, named in either of the two forms
    /// a record identifies its customer by.
    #[must_use]
    pub fn names_customer(&self, customer: &str) -> bool {
        (!self.customer_aws_account_id.is_empty() && self.customer_aws_account_id == customer)
            || (!self.customer_identifier.is_empty() && self.customer_identifier == customer)
    }

    /// Whether usage at `at_secs` falls inside the license's activation period.
    #[must_use]
    pub fn active_at(&self, at_secs: i64) -> bool {
        at_secs >= self.active_from_secs
            && self
                .active_until_secs
                .is_none_or(|active_until| at_secs <= active_until)
    }
}

/// One record's claim on a license: the ARN it named, the customer it meters usage for,
/// and the instant that usage falls at.
#[derive(Debug, Clone, Copy)]
pub struct LicensedUsage<'a> {
    /// The record's `LicenseArn`, `None` when it named none.
    pub license_arn: Option<&'a str>,
    /// The customer the record identified, in whichever form it named.
    pub customer: &'a str,
    /// The instant the record reported its usage at, in epoch seconds.
    pub timestamp_secs: i64,
}

impl MeteringState {
    /// The one published product a set of license-named records meters against, or
    /// `None` when those records cannot be metered as licensed usage at all.
    ///
    /// Every claim must resolve: `InvalidLicenseException` is documented as "Ensure the
    /// LicenseArn is valid, matches the customer, and usage is within the license
    /// activation period", and "each `BatchMeterUsage` request is for only one
    /// product", so a claim naming no license, a license this store does not hold, a
    /// license granted to another customer, a license whose activation period does not
    /// cover the reported instant, a license for a product no seller published here, or
    /// a second license naming a different product all answer `None`.
    #[must_use]
    pub fn licensed_product(&self, usages: &[LicensedUsage<'_>]) -> Option<String> {
        let mut resolved: Option<&str> = None;
        for usage in usages {
            let license = self.licenses.get(usage.license_arn?)?;
            if !license.names_customer(usage.customer)
                || !license.active_at(usage.timestamp_secs)
                || !self.products.contains_key(&license.product_code)
            {
                return None;
            }
            match resolved {
                Some(product) if product != license.product_code => return None,
                _ => resolved = Some(&license.product_code),
            }
        }
        resolved.map(ToString::to_string)
    }
}
