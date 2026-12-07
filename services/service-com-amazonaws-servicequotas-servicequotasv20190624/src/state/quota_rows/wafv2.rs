// SPDX-License-Identifier: CC0-1.0

//! AWS WAF's published default-quota catalog, under the `wafv2` `ServiceCode`.

use super::*;

/// AWS WAF's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `wafv2` service code (what `aws
/// service-quotas list-aws-default-service-quotas --service-code wafv2` reports, which is
/// the "AWS WAF quotas" page of the AWS WAF Developer Guide), and the `QuotaCode`s that
/// catalog is keyed on.
///
/// MOST rows are published as quotas OF A RESOURCE rather than of the account: the
/// protections a regional web ACL carries are counted on the web ACL, so each such row
/// names the resource type that plane applies to and the level AWS publishes the quota as
/// adjustable at ([`QuotaRow::adjustable_at`]), and reports the
/// RESOURCE scope on every record of it, because the plane it is counted on is the
/// resource whichever record is read ([`QuotaRow::counted_per_resource`]). The level is the
/// one the service publishes for the quota: `ALL` for a plane an increase may be asked for
/// per web ACL as well as account-wide, `ACCOUNT` for one that is raised only account-wide.
///
/// The recorded listing states the quota published under `L-B32E8672` (the API Gateway
/// REST API associations of one regional web ACL, 100, scoped to the web ACL), under
/// `L-D6DA96AE` (the account's regional IP sets, 100, metered by the `AWS/Usage`
/// `ResourceCount` of that plane over the window those counts are published over), under
/// `L-5B2F9B11` (the AWS AppSync GraphQL API associations of one regional web ACL, 100,
/// scoped to the web ACL the same way), under `L-71C2E81B` (the custom response bodies of
/// one regional web ACL or rule group, published as ADJUSTABLE and as a quota of the web
/// ACL, adjustable at the `ALL` level, under the name it states for it), under `L-D95DED7E`
/// (the inspectable request-body size, in kilobytes, of the protections it names, 64, NOT
/// adjustable), under `L-BF0029B0` (the account's regional REGEX PATTERN SETS, published
/// as adjustable and metered by the `AWS/Usage` `ResourceCount` of that plane's own series
/// over the window those counts are published over), under `L-D9F31E8A` (the WEB ACL
/// CAPACITY UNITS of one regional web ACL, 5000, NOT adjustable, scoped to the web ACL) and
/// under `L-C5E4D334` (the ALB associations of one regional web ACL,
/// ADJUSTABLE and scoped to the web ACL, under the name it states for it), under
/// `L-0224FEE0` (the CHARACTERS one regex pattern of the account may hold, 200) and under
/// `L-2D9CB303` (the CUSTOM REQUEST HEADERS of one regional web ACL or rule group,
/// ADJUSTABLE and scoped to the web ACL at the `ALL` level), under `L-2B217866` (the Amazon
/// Bedrock AgentCore Gateway associations of one regional web ACL), under `L-9FD4FE94` (the
/// Amazon Cognito user pool associations of one regional web ACL, 100), under `L-3D6A3ADF`
/// (the AWS App Runner service associations of one regional web ACL), under `L-291AF103`
/// (the PATTERNS one regex pattern set of the account may hold) and under `L-11D00F38` (the
/// TOKEN DOMAINS of one regional web ACL), beside the sentence it states
/// for each of those.
///
/// THE ADJUSTABILITY OF A CODE is reported by the recorded listing per CODE rather than per
/// plane, so every row below carries the adjustability recorded for ITS code — and, for a
/// row scoped to the web ACL, the level that follows from it: a plane the service raises
/// per resource as well as account-wide is published at the `ALL` level, one it raises only
/// account-wide at the `ACCOUNT` level.
///
/// THE SENTENCE CLASS. AWS WAF words a regional quota as the plane the quota's own name
/// states followed by `for regional` — the recorded capacity-unit row reads `The maximum
/// number of web ACL capacity units allowed in a web ACL for regional.` — so a row of that
/// class carries that sentence with its own plane in it rather than one worded here.
///
/// The rule-group capacity, the
/// `GetSampledRequests` rate, the retained
/// managed-rule-group versions, the statement nesting depth of one rule, the rule groups
/// of one web ACL, the rule groups and regex pattern sets of a Region, the regular
/// expressions of one regex pattern set, the resources associated with one web ACL and the
/// rate-based rules of one web ACL this catalog used to key on those codes are NOT
/// published
/// here: no source available here states AWS's code for them, so they are left to the
/// default-quota-set gap rather than served under another quota's code. A row whose
/// published `Description` no source available here states carries none, rather than a
/// sentence this emulator words itself.
///
/// The per-web-ACL IP set references,
/// which this catalog used to key on `L-BF0029B0`, are carried by `L-08788A4E` as the
/// module header says a code whose own quota no source names does.
/// That is not a claim that AWS publishes that plane under that code, and it is replaced
/// the moment the quota that code publishes can be sourced. The rules of one rule group and
/// the tags of one resource, which this catalog used to key on `L-D9F31E8A` and
/// `L-C5E4D334`, are left with no code of their own and are therefore published under no
/// row.
pub(in crate::state) fn wafv2_quotas() -> Vec<QuotaRow> {
    vec![
        // The CHARACTERS one regex pattern of the account may hold, which the recorded
        // listing publishes under this code as a per-account plane of the regional class.
        quota(
            "Maximum number of characters allowed in a regex pattern per account in WAF for \
             regional",
            200.0,
        )
        .code("L-0224FEE0")
        .fixed()
        .describe(
            "The maximum number of characters allowed in a regex pattern in your account \
             for regional.",
        ),
        quota("Custom headers per rule", 5.0)
            .code("L-030B54CC")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of custom headers inserted by one rule."),
        quota("Text transformations per rule", 10.0)
            .code("L-041DD6D3")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of text transformations in one rule."),
        // A code whose own published quota no source available here states, carrying the
        // plane the `L-BF0029B0` binding displaced (see the header), at this code's own
        // recorded adjustability and the level that follows from it.
        quota("IP set references per web ACL", 50.0)
            .code("L-08788A4E")
            .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of IP set references in one web ACL."),
        quota("IP addresses per IP set", 10_000.0)
            .code("L-0A8A309C")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of IP address ranges in one IP set."),
        // The TOKEN DOMAINS of one regional web ACL, which the recorded listing publishes
        // under this code under the name it states for the plane. The regex pattern sets of
        // a Region this code had carried are left with no code of their own and are
        // therefore published under no row (see the header).
        quota("Number of token domains per web ACL for regional", 10.0)
            .code("L-11D00F38")
            .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of token domains per web ACL for regional."),
        // The PATTERNS one regex pattern set of the account may hold, which the recorded
        // listing publishes under this code as a per-account plane of the regional class.
        // The regular expressions of one regex pattern set this code had carried are left
        // with no code of their own and are therefore published under no row (see the
        // header).
        quota(
            "Maximum number of patterns in a regex pattern set per account in WAF for \
             regional",
            10.0,
        )
        .code("L-291AF103")
        .fixed()
        .describe(
            "The maximum number of patterns in a regex pattern set in your account for \
             regional.",
        ),
        // The Amazon Bedrock AgentCore Gateway associations of ONE regional web ACL, which
        // the recorded listing publishes under this code: a row of the association class,
        // so it is counted on the web ACL and raised per web ACL as well as account-wide.
        // The rule groups of a Region this code had carried are left with no code of their
        // own and are therefore published under no row (see the header).
        quota(
            "Maximum number of Amazon Bedrock AgentCore Gateway associations per web ACL in \
             WAF for regional",
            100.0,
        )
        .code("L-2B217866")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of Amazon Bedrock AgentCore Gateway associations per web ACL \
             for regional.",
        ),
        // The CUSTOM REQUEST HEADERS of one regional web ACL or rule group, which the
        // recorded listing publishes under this code as ADJUSTABLE and as a quota OF the
        // web ACL, adjustable at the `ALL` level, under the sentence of the regional class
        // and the name of the per-web-ACL-or-rule-group class (`L-71C2E81B`).
        quota(
            "Maximum number of custom request headers per web ACL or rule group for \
             regional",
            100.0,
        )
        .code("L-2D9CB303")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of custom request headers per web ACL or rule group for \
             regional.",
        ),
        quota("Web ACLs per Region", 100.0)
            .code("L-2EC3DE7B")
            .describe("The maximum number of web ACLs in this account in the current Region."),
        // The AWS App Runner SERVICE associations of ONE regional web ACL, which the
        // recorded listing publishes under this code under the name it states for the plane,
        // at the limit the class's other association planes are published at. The
        // rate-based rules of one web ACL this code had carried are left with no code of
        // their own and are therefore published under no row (see the header).
        quota(
            "AWS App Runner service associations per web ACL for regional",
            100.0,
        )
        .code("L-3D6A3ADF")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of AWS App Runner service associations per web ACL for \
             regional.",
        ),
        quota("Logging configurations per web ACL", 1.0)
            .code("L-45C90A8A")
            .fixed()
            .describe("The maximum number of logging configurations on one web ACL."),
        // The AWS AppSync GraphQL API associations of ONE regional web ACL, which AWS
        // publishes as adjustable for an individual web ACL as well as for the account,
        // counted on the web ACL.
        quota(
            "Maximum number of AWS AppSync GraphQL API associations per web ACL in WAF for \
             regional",
            100.0,
        )
        .code("L-5B2F9B11")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of AWS AppSync GraphQL API associations per web ACL for \
             regional.",
        ),
        quota("Managed rule groups per web ACL", 10.0)
            .code("L-5E8DF1EF")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of managed rule groups referenced by one web ACL."),
        quota("Labels per rule", 50.0)
            .code("L-6F32B880")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of labels added by one rule."),
        // The custom response bodies of one regional web ACL or rule group, which the
        // recorded listing publishes under this code as ADJUSTABLE and as a quota OF the
        // web ACL — so the row carries that level and that resource type — under the name
        // and the sentence it states for it.
        quota(
            "Maximum number of custom response bodies per web ACL or rule group for \
             regional",
            50.0,
        )
        .code("L-71C2E81B")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of custom response bodies per web ACL or rule group for \
             regional.",
        ),
        quota("Token domains per web ACL", 10.0)
            .code("L-74EBD1DD")
            .fixed()
            .describe("The maximum number of token domains configured on one web ACL."),
        quota("Body inspection size for CloudFront distributions", 65_536.0)
            .code("L-8B48556D")
            .unit("Bytes")
            .fixed()
            .describe(
                "The maximum size, in bytes, of the request body AWS WAF inspects for a \
                 CloudFront distribution.",
            ),
        quota("Body inspection size for regional resources", 8192.0)
            .code("L-91DEFBB6")
            .unit("Bytes")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe(
                "The maximum size, in bytes, of the request body AWS WAF inspects for a \
                 regional resource.",
            ),
        quota("Web ACLs per Firewall Manager policy", 1.0)
            .code("L-9E6FF091")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of web ACLs created by one Firewall Manager policy."),
        // The Amazon Cognito USER POOL associations of ONE regional web ACL, which the
        // recorded listing publishes under this code at 100: a row of the association
        // class, counted on the web ACL and raised per web ACL as well as account-wide. The
        // resources associated with one web ACL this code had carried are left with no code
        // of their own and are therefore published under no row (see the header).
        quota(
            "Maximum number of Amazon Cognito user pool associations per web ACL in WAF for \
             regional",
            100.0,
        )
        .code("L-9FD4FE94")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of Amazon Cognito user pool associations per web ACL for \
             regional.",
        ),
        quota("CAPTCHA immunity time", 300.0)
            .code("L-A85235F6")
            .unit("Seconds")
            .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe(
                "The time, in seconds, that a client is immune from CAPTCHA after solving \
                 one.",
            ),
        quota("Challenge immunity time", 300.0)
            .code("L-B1635397")
            .unit("Seconds")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe(
                "The time, in seconds, that a client is immune from a challenge after \
                 passing one.",
            ),
        quota("Characters per regular expression", 512.0)
            .code("L-B24834C1")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of characters in one regular expression."),
        // The API Gateway REST API associations of ONE regional web ACL, which AWS
        // publishes as adjustable for an individual web ACL as well as for the account,
        // counted on the web ACL.
        quota(
            "Maximum number of Amazon API Gateway REST API associations per web ACL in WAF \
             for regional",
            100.0,
        )
        .code("L-B32E8672")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of Amazon API Gateway REST API associations per web ACL for \
             regional.",
        ),
        // The account's regional REGEX PATTERN SETS, metered by the `AWS/Usage`
        // `ResourceCount` of that plane: naming the metric also carries the window those
        // counts are published over.
        quota("Maximum regex pattern sets per account in WAF for regional", 10.0)
            .code("L-BF0029B0")
            .metric(usage_metric(
                WAF_USAGE_METRIC_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "RegexPatternSetsPerAccountRegional"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The maximum number of regex pattern sets you can create in your account \
                 for regional.",
            ),
        quota("Scope-down statements per managed rule group", 1.0)
            .code("L-C5BCD850")
            .describe(
                "The maximum number of scope-down statements on one managed rule group \
                 reference.",
            ),
        // The ALB associations of ONE regional web ACL, which the
        // recorded listing publishes under this code as adjustable and as a quota of the
        // web ACL, like the other association planes of the class, under the name it states
        // for it — which names the load balancer by its initials. Its published limit is
        // not among the data available here, so it carries the one the class's other
        // association planes are published at, marked here rather than cited.
        quota(
            "Maximum number of ALB associations per web ACL in WAF for regional",
            100.0,
        )
        .code("L-C5E4D334")
        .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe("The maximum number of ALB associations per web ACL for regional."),
        quota("Excluded rules per managed rule group", 50.0)
            .code("L-C928281E")
            .fixed()
            .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe(
                "The maximum number of rules excluded from one managed rule group \
                 reference.",
            ),
        quota("Request sampling window", 3.0)
            .code("L-CCCD1D7B")
            .unit("Hours")
            .fixed()
            .describe("The time, in hours, over which sampled requests are available."),
        // The account's regional IP sets, metered by the `AWS/Usage` `ResourceCount` of
        // that plane: naming the metric also carries the window those counts are published
        // over.
        quota("Maximum IP sets per account in WAF for regional", 100.0)
            .code("L-D6DA96AE")
            .metric(usage_metric(
                WAF_USAGE_METRIC_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "IpSetsPerAccountRegional"),
                    ("Type", "Resource"),
                ],
            ))
            .describe("The maximum number of IP sets you can create in your account for regional."),
        // The request body AWS WAF inspects for the protections the quota's own name
        // lists, which the service publishes in kilobytes with the unit in that name.
        quota(
            "Maximum size in kilobytes of a web request body that can be inspected for \
             CloudFront, API Gateway, Amazon Cognito, App Runner, and Verified Access \
             protections",
            64.0,
        )
        .code("L-D95DED7E")
        .fixed()
        .describe(
            "The maximum size in kilobytes of a web request body that can be inspected for \
             CloudFront, API Gateway, Amazon Cognito, App Runner, and Verified Access \
             protections.",
        ),
        // The WEB ACL CAPACITY UNITS of ONE regional web ACL, which the recorded listing
        // publishes under this code as a quota of the web ACL and as NOT adjustable.
        quota(
            "Maximum number of web ACL capacity units in a web ACL in WAF for regional",
            5000.0,
        )
        .code("L-D9F31E8A")
        .fixed()
        .adjustable_at(LEVEL_ACCOUNT, "AWS::WAFv2::WebACL")
        .counted_per_resource()
        .describe(
            "The maximum number of web ACL capacity units allowed in a web ACL for \
             regional.",
        ),
        quota("Web ACLs per CloudFront distribution", 1.0)
            .code("L-E4E414A8")
            .adjustable_at(LEVEL_ALL, "AWS::WAFv2::WebACL")
            .counted_per_resource()
            .describe("The maximum number of web ACLs associated with one CloudFront distribution."),
    ]
}

/// The name `AWS/Usage` publishes AWS WAF's RESOURCE counts under.
///
/// SOURCE: the recorded default-quota listing of `wafv2`, whose metered row carries this
/// `Service` dimension. It is the dimension value a `GetMetricData` query has to name for
/// one of these counts, so it is held once here rather than spelled at each row.
const WAF_USAGE_METRIC_SERVICE: &str = "AWS WAF";
