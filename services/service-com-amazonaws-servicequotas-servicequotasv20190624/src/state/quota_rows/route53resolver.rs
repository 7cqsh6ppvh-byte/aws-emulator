// SPDX-License-Identifier: CC0-1.0

//! Amazon Route 53 Resolver's published default-quota catalog.

use super::*;

/// Amazon Route 53 Resolver's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `route53resolver` service code
/// (the "Quotas on Route 53 Resolver" page of the Amazon Route 53 Developer Guide,
/// which publishes the Resolver planes beside the DNS Firewall ones), and the recorded
/// default-quota listing of that code for which `QuotaCode` names which quota. The
/// rest of the service's published catalog names no quota this catalog can cite under
/// the remaining codes that listing reports, so those rows are left to the
/// default-quota-set gap rather than published under a guessed binding (see
/// [`super::descriptive_quota_code`]).
///
/// That listing does state two further quotas of this service: the DOMAIN-LIST plane of the
/// account (`L-9FA3C0A4`, published as adjustable, with the sentence it states for it) and
/// the RULE plane of one DNS Firewall rule group (`L-F763F4D9`), so those are published here
/// under those codes; the sentence the rule plane is published with is not among the data
/// available here, so it is worded in this service's own DNS Firewall voice rather than
/// cited.
pub(in crate::state) fn route53resolver_quotas() -> Vec<QuotaRow> {
    vec![
        quota("DNS Firewall rules groups per Region", 1000.0)
            .code("L-02CC8B74")
            .describe("The maximum number of DNS Firewall rules groups per Region."),
        quota("DNS Firewall rule group associations per VPC", 5.0)
            .code("L-15219E1D")
            .fixed()
            .describe(
                "The maximum number of DNS Firewall rule groups that you can associate to a \
                 VPC.",
            ),
        // A plane counted in DOMAIN NAMES rather than in resources: the size of the
        // domain list a file imported from Amazon S3 may carry.
        quota("Domains in a file imported from S3", 250_000.0)
            .code("L-1B2BDF0A")
            .describe(
                "The maximum number of domains that you can import from a single file that's \
                 stored in an Amazon S3 bucket.",
            ),
        // The ENDPOINT plane of a Region, which the recorded listing publishes under
        // this code as adjustable, at its published default, and names in the "Maximum
        // number of …" form this service's own sentences use — while publishing its
        // SENTENCE as the plane's phrase alone.
        quota("Maximum number of resolver endpoints per AWS Region", 4.0)
            .code("L-4A669CC0")
            .describe("Resolver endpoints per AWS Region"),
        // The two Resolver planes whose sentence this service publishes in the
        // "Maximum number of …" form, with no closing period: the rules of a Region
        // and the targets of one rule.
        quota("Resolver rules per AWS Region", 1000.0)
            .code("L-51D8A1FB")
            .describe("Maximum number of resolver rules per AWS Region"),
        // The DOMAIN plane of the account, which the recorded listing publishes under
        // this code at its published default and with the sentence it states for it: the
        // domains are counted ACROSS the account's domain lists, not per list.
        quota("Domains per account", 100_000.0)
            .code("L-740A4B31")
            .describe(
                "The maximum number of domains that you can specify across all of the \
                 domain lists for an account.",
            ),
        // The Route 53 Profiles plane of the service: its name, sentence, adjustability
        // and VALUE are all the recorded listing's.
        quota("Resolver rule associations to a Route 53 Profile.", 1000.0)
            .code("L-8B4B9B75")
            .describe(
                "The maximum number of Resolver rule associations per Route 53 Profile.",
            ),
        // The VPC-association plane of a Region: how many associations between resolver
        // rules and VPCs the Region may hold, which the recorded listing publishes under
        // this code at its published default.
        quota(
            "Associations between resolver rules and VPCs per AWS Region",
            2000.0,
        )
        .code("L-94E19253")
        .describe("Maximum number of associations between resolver rules and VPCs per AWS Region"),
        // The DOMAIN-LIST plane of the account, published under the code the recorded
        // listing states for it, as adjustable and with that listing's sentence: the lists
        // themselves, which the domain plane above counts the domains across.
        quota("Domain lists per account", 1000.0)
            .code("L-9FA3C0A4")
            .describe("The maximum number of domain lists for an account."),
        // The IP-address plane of ONE resolver endpoint, which AWS publishes as
        // adjustable, beside the target plane of a rule below, which it publishes as
        // fixed at the same count.
        quota("IP addresses per resolver endpoint", 6.0)
            .code("L-D2FE9758")
            .describe("Maximum number of IP addresses per resolver endpoint"),
        // The target plane of a rule, which AWS publishes as not adjustable.
        quota("Target IP addresses per resolver rule", 6.0)
            .code("L-D74B6237")
            .fixed()
            .describe("Maximum number of target IP addresses per resolver rule"),
        // The RULE plane of ONE DNS Firewall rule group, published under the code and at
        // the limit the recorded listing states for it. Its sentence is not among the data
        // available here, so it is worded in the DNS Firewall voice this service words such
        // a row with rather than cited.
        quota("Rules in a DNS Firewall rule group", 100.0)
            .code("L-F763F4D9")
            .describe("The maximum number of rules in a DNS Firewall rule group."),
        // The DNS Firewall plane of a Route 53 Profile, which the recorded listing
        // publishes under this code as NOT adjustable, names with the closing stop
        // the Profiles plane above carries, and words as the rule groups that can be
        // ASSOCIATED TO a Profile.
        quota(
            "DNS Firewall rule groups associations to a Route 53 Profile.",
            5.0,
        )
        .code("L-F8A07EF1")
        .fixed()
        .describe(
            "The maximum number of DNS Firewall rule groups that can be associated to a \
             Route 53 Profile.",
        ),
    ]
}
