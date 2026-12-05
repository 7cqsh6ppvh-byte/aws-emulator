// SPDX-License-Identifier: CC0-1.0

//! What `ListAWSDefaultServiceQuotas` publishes under a `QuotaCode` for the seven service
//! codes whose rows were bound to the wrong code: `codecatalyst`, `databrew`, `fms`, `fsx`,
//! `gamelift`, `glue` and `kms`.
//!
//! THE RULE: within one `ServiceQuota`, the `QuotaCode` identifies the quota whose
//! `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric` and
//! `Description` the row reports — so a code never answers with a neighbouring quota's
//! facts, and a quota whose own code no source states is published under NO code rather
//! than under another quota's. `QuotaCode` is the only key `GetAWSDefaultServiceQuota`,
//! `GetServiceQuota`, `RequestServiceQuotaIncrease` and the change history take, which is
//! why the pairing is the contract and not a presentation detail.
//!
//! The table spans what the rule generalises over rather than one row: seven service codes;
//! both DIRECTIONS of the fault (a code that answered a per-API throttle rate now answering
//! the counted or measured plane it publishes, and a code that answered one resource plane
//! now answering its own); counted, measured and rate rows; `Unit` `None` beside
//! `Gigabytes`; rows published as adjustable beside rows published as fixed; values from 5
//! to 1 000 000; and rows no report cited (`kms/L-171660E4`, `glue/L-83192DBF`) so the rule
//! is asserted past the cited cases. Every row is read through BOTH listings and BOTH
//! code-keyed single reads, because a client resolves a limit by its code on either plane.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of each
//! of the seven service codes, which states which quota a code publishes and the members it
//! publishes under it; where it states a quota but not one of its members, the row tables in
//! `src/state/quota_rows.rs` and `src/state/quota_rows/*.rs` name beside the row the class
//! the member was taken from. ONE row is not a sourced binding and says so where it is
//! pinned: `fsx/L-0CD18A5D`, a code the recording carries a row for while naming no quota for
//! it, which therefore keeps the plane a sourced binding displaced — for that row what is
//! asserted is that the code keeps resolving and that the plane it carries is published under
//! exactly one code, not that AWS publishes that plane under that code. No value here is a
//! per-run one: a published catalog row is the same for every caller.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `codes_publishing`,
//! `walk_pages`) is the one `quota_workflow.rs` owns.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::quota_workflow::{
    client, codes_publishing, default_quotas_by_code, emulator, walk_pages, Client,
};

/// One published row: the quota AWS publishes under `quota_code`, as that code must report
/// it.
struct Bound {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    unit: &'static str,
    adjustable: bool,
    /// The sentence the row publishes, or `None` for a row whose own published sentence no
    /// source available here states, which therefore carries none.
    description: Option<&'static str>,
    /// `(PeriodValue, PeriodUnit)` for a row AWS publishes as a RATE; `None` for a counted
    /// or measured plane, which is published over no window.
    period: Option<(i64, &'static str)>,
}

/// A counted or measured plane: published over no window, with `Unit` `None` unless the row
/// says otherwise.
const fn plane(
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    adjustable: bool,
    description: Option<&'static str>,
) -> Bound {
    Bound {
        service_code,
        quota_code,
        quota_name,
        value,
        unit: "None",
        adjustable,
        description,
        period: None,
    }
}

/// The rows this suite pins.
const BOUND: &[Bound] = &[
    // codecatalyst — the project-blueprint plane and the package-asset FILE SIZE, two codes
    // that answered nothing before, beside a package plane that answered one already. The
    // size row is measured rather than counted, so it publishes no sentence of this
    // service's counted-plane class.
    plane(
        "codecatalyst",
        "L-4C7E2CDD",
        "Number of project blueprints",
        100.0,
        false,
        None,
    ),
    plane(
        "codecatalyst",
        "L-6FC3E6A1",
        "Package asset file size",
        5.0,
        false,
        None,
    ),
    plane(
        "codecatalyst",
        "L-861435F6",
        "Number of assets in a version",
        150.0,
        false,
        Some("The maximum number of assets in a package version"),
    ),
    // databrew — the two planes of the JOB class, which are separate quotas under separate
    // codes, and the per-ruleset RULE plane.
    plane(
        "databrew",
        "L-935D4120",
        "Concurrent jobs per AWS account",
        10.0,
        true,
        None,
    ),
    plane(
        "databrew",
        "L-0D2C4DFC",
        "Jobs per AWS account",
        100.0,
        true,
        None,
    ),
    plane("databrew", "L-640ABD4F", "Rules per ruleset", 100.0, true, None),
    plane(
        "databrew",
        "L-5748848E",
        "Open projects per AWS account",
        10.0,
        true,
        None,
    ),
    // fms — a per-policy TAG plane under a code that answered an organization-wide list
    // plane, and two Network Firewall policy limits under codes that answered per-API
    // throttle rates, one of them published as fixed.
    plane(
        "fms",
        "L-07FCB28B",
        "Tags to include or exclude resources per policy",
        8.0,
        true,
        Some(
            "The maximum number of tags that you can use to include or exclude resources for \
             a Firewall Manager policy.",
        ),
    ),
    plane(
        "fms",
        "L-F4032167",
        "IPV4 CIDRs for a Network Firewall policy",
        50.0,
        true,
        Some(
            "The maximum number of IPV4 CIDRs that you can use in a Firewall Manager Network \
             Firewall policy.",
        ),
    ),
    plane(
        "fms",
        "L-9E030C62",
        "Stateful rule groups per Network Firewall policy",
        20.0,
        false,
        Some(
            "The maximum number of stateful rule groups that you can use in a Firewall \
             Manager Network Firewall policy.",
        ),
    ),
    // fsx — the per-family planes of three families: a COUNT, a THROUGHPUT capacity and an
    // SSD capacity, each under the code its own family's plane is published under, beside
    // the capacity plane the first of them displaced, which keeps a code of the service.
    plane(
        "fsx",
        "L-5B89F9CE",
        "Windows file systems",
        100.0,
        true,
        Some(
            "The maximum number of Amazon FSx for Windows File Server file systems that you \
             can create in this account.",
        ),
    ),
    // NOT a sourced binding, and the one row of this table that is not: the recorded listing
    // carries a row for this code but names no quota for it, so it keeps the plane the sourced
    // `L-5B89F9CE` binding above displaced. What is pinned here is that the code keeps
    // resolving and that the plane it carries is published under exactly one code — never that
    // AWS publishes that plane under this code (`src/state/quota_rows.rs` marks it so too).
    plane(
        "fsx",
        "L-0CD18A5D",
        "Lustre total storage capacity",
        1_048_576.0,
        true,
        Some("The maximum total storage capacity of Lustre file systems."),
    ),
    plane(
        "fsx",
        "L-4EDE4065",
        "OpenZFS throughput capacity",
        10_240.0,
        true,
        Some(
            "The total amount of throughput capacity (in MBps) allowed for all Amazon FSx for \
             OpenZFS file systems in this account.",
        ),
    ),
    plane(
        "fsx",
        "L-88479C21",
        "OpenZFS SSD storage capacity",
        524_288.0,
        true,
        Some(
            "The maximum amount of SSD storage capacity (in GiB) for all Amazon FSx for \
             OpenZFS file systems that you can have in this account.",
        ),
    ),
    // gamelift — a per-instance COUNT published as fixed, a per-fleet volume published in
    // GIGABYTES (the one row of this table whose `Unit` is not `None`), and the
    // matchmaking-ticket player plane at the limit its own code publishes.
    plane(
        "gamelift",
        "L-C30AA854",
        "Server processes per instance (Server SDK v3 and up)",
        50.0,
        false,
        Some("The maximum number of server processes allowed per instance (Server SDK v3 and up)."),
    ),
    Bound {
        service_code: "gamelift",
        quota_code: "L-BFEEB817",
        quota_name: "Managed EC2 fleet EBS volume",
        value: 50.0,
        unit: "Gigabytes",
        adjustable: true,
        description: Some(
            "The maximum EBS volume size (in gigabytes) allowed per managed EC2 fleet.",
        ),
        period: None,
    },
    plane(
        "gamelift",
        "L-67477D57",
        "Players per matchmaking ticket",
        10.0,
        false,
        Some("The maximum number of players that can be included in a matchmaking ticket."),
    ),
    // glue — four codes that answered a throttle rate or another plane's row, now answering
    // the account planes they publish, beside the security-configuration plane one of them
    // had borrowed its row from, which is a row no report cited.
    plane(
        "glue",
        "L-94D025B7",
        "Max tables per account",
        1_000_000.0,
        true,
        Some("The maximum number of tables in your account."),
    ),
    plane(
        "glue",
        "L-4071B0E3",
        "Number of crawlers running concurrently per account",
        150.0,
        true,
        Some("The maximum number of crawlers running concurrently in your account."),
    ),
    plane(
        "glue",
        "L-EEC98450",
        "Max jobs per trigger",
        50.0,
        true,
        Some("The maximum number of jobs per trigger."),
    ),
    plane(
        "glue",
        "L-7DD7C33A",
        "Workflows per account",
        250.0,
        true,
        Some("The maximum number of workflows in your account."),
    ),
    plane(
        "glue",
        "L-ACAC12B6",
        "Max concurrent data quality ruleset recommendation runs per account",
        25.0,
        true,
        Some(
            "The maximum number of concurrent data quality ruleset recommendation runs in your \
             account.",
        ),
    ),
    plane(
        "glue",
        "L-83192DBF",
        "Max security configurations per account",
        250.0,
        true,
        Some("The maximum number of security configurations in your account."),
    ),
    // kms — three request rates no code answered before, the rate this service publishes as
    // NOT adjustable, and a rate row no report cited, all of one class: a one-second window
    // and the sentence the class is worded with.
    Bound {
        service_code: "kms",
        quota_code: "L-D7711EF4",
        quota_name: "GetKeyRotationStatus request rate",
        value: 1000.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "Maximum GetKeyRotationStatus requests per second. When you reach this quota, KMS \
             rejects requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
    Bound {
        service_code: "kms",
        quota_code: "L-E1C93865",
        quota_name: "ReplicateKey request rate",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "Maximum ReplicateKey requests per second. When you reach this quota, KMS rejects \
             requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
    Bound {
        service_code: "kms",
        quota_code: "L-CE1DB614",
        quota_name: "DisableKeyRotation request rate",
        value: 5.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "Maximum DisableKeyRotation requests per second. When you reach this quota, KMS \
             rejects requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
    Bound {
        service_code: "kms",
        quota_code: "L-FB1A2EEA",
        quota_name: "RotateKeyOnDemand request rate",
        value: 5.0,
        unit: "None",
        adjustable: false,
        description: Some(
            "Maximum RotateKeyOnDemand requests per second. When you reach this quota, KMS \
             rejects requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
    Bound {
        service_code: "kms",
        quota_code: "L-171660E4",
        quota_name: "ListKeyRotations request rate",
        value: 100.0,
        unit: "None",
        adjustable: true,
        description: Some(
            "Maximum ListKeyRotations requests per second. When you reach this quota, KMS \
             rejects requests for this operation for the remainder of the interval.",
        ),
        period: Some((1, "SECOND")),
    },
];

/// The quota NAMES a sourced binding DISPLACED: a quota this catalog used to publish under a
/// code the recording binds to another quota, and whose own code no source available here
/// states — so it is published under NO code of the service rather than under a neighbour's.
///
/// SOURCE: the same recorded listings. Each name below is what one of the codes in [`BOUND`]
/// used to answer with.
const DISPLACED: &[(&str, &str)] = &[
    ("fms", "Applications lists per organization"),
    ("fms", "Rate of PutPolicy requests"),
    ("fms", "Rate of ListAppsLists requests"),
    ("fsx", "Windows File Server file systems"),
    ("fsx", "ONTAP storage virtual machines per file system"),
    ("fsx", "ONTAP total SSD IOPS"),
    ("gamelift", "Rate of SearchGameSessions requests"),
    ("gamelift", "Rate of DescribeGameSessionDetails requests"),
    ("glue", "Rate of BatchGetPartition requests"),
    ("glue", "Rate of GetUserDefinedFunction requests"),
    ("glue", "Security configurations per account"),
    ("glue", "Interactive sessions per account"),
];

/// Every catalog these rows belong to, keyed by `QuotaCode`, read over the wire once.
async fn catalogs(caller: &Client) -> BTreeMap<&'static str, BTreeMap<String, Value>> {
    let mut catalogs: BTreeMap<&'static str, BTreeMap<String, Value>> = BTreeMap::new();
    for service_code in BOUND
        .iter()
        .map(|row| row.service_code)
        .chain(DISPLACED.iter().map(|(service_code, _)| *service_code))
    {
        if !catalogs.contains_key(service_code) {
            catalogs.insert(
                service_code,
                default_quotas_by_code(caller, service_code).await,
            );
        }
    }
    catalogs
}

/// RULE: the row published under a `QuotaCode` reports that quota's own members — in the
/// default listing and the code-keyed default read alike.
#[tokio::test]
async fn a_default_row_reports_the_quota_published_under_its_own_code() {
    let engine = emulator();
    let region = "eu-west-2";
    let caller = client(&engine, region);

    let catalogs = catalogs(&caller).await;
    for row in BOUND {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let listed = catalogs[row.service_code]
            .get(row.quota_code)
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: every code this catalog publishes keeps a row, got the codes \
                     {:?}",
                    catalogs[row.service_code].keys().collect::<Vec<_>>()
                )
            });

        assert_eq!(
            (
                listed["QuotaName"].as_str(),
                listed["Value"].as_f64(),
                listed["Unit"].as_str(),
                listed["Adjustable"].as_bool(),
                listed["GlobalQuota"].as_bool(),
            ),
            (
                Some(row.quota_name),
                Some(row.value),
                Some(row.unit),
                Some(row.adjustable),
                Some(false),
            ),
            "case {case}: expected the quota AWS publishes under this code, got {listed}"
        );
        assert_eq!(
            listed["Description"].as_str(),
            row.description,
            "case {case}: a row carries its own quota's sentence, and none where no source \
             states one, got {listed}"
        );
        assert_eq!(
            listed["Period"],
            match row.period {
                Some((value, unit)) => json!({"PeriodValue": value, "PeriodUnit": unit}),
                None => Value::Null,
            },
            "case {case}: a rate is published over its own window and a counted plane over \
             none, got {listed}"
        );
        assert_eq!(
            listed["QuotaArn"],
            json!(format!(
                "arn:aws:servicequotas:{region}::{}/{}",
                row.service_code, row.quota_code
            )),
            "case {case}: a default quota's ARN names the Region and no account, got {listed}"
        );

        // The code-keyed single read answers exactly the record the listing carries, so a
        // client that resolved the code either way reads one quota.
        let read = caller
            .ok(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code}),
            )
            .await["Quota"]
            .clone();
        assert_eq!(
            &read, listed,
            "case {case}: the single read must answer the record the listing carries, got {read}"
        );
    }
}

/// RULE, on the APPLIED plane: while nothing is applied over it, the value in force and the
/// name a client reads by the code are the published quota's own, through the applied
/// listing and the applied single read.
#[tokio::test]
async fn an_applied_read_resolves_the_same_quota_by_its_code() {
    let engine = emulator();
    let caller = client(&engine, "ap-northeast-1");

    let mut applied_listings: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for row in BOUND {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});

        let applied = caller.ok("GetServiceQuota", pair.clone()).await["Quota"].clone();
        assert_eq!(
            (
                applied["QuotaName"].as_str(),
                applied["Value"].as_f64(),
                applied["Unit"].as_str(),
                applied["Adjustable"].as_bool(),
            ),
            (
                Some(row.quota_name),
                Some(row.value),
                Some(row.unit),
                Some(row.adjustable),
            ),
            "case {case}: the applied plane resolves the same quota at its published default, \
             got {applied}"
        );

        if !applied_listings.contains_key(row.service_code) {
            let listing = walk_pages(
                &caller,
                "ListServiceQuotas",
                &json!({"ServiceCode": row.service_code}),
                "Quotas",
                None,
            )
            .await;
            applied_listings.insert(row.service_code, listing);
        }
        let listing = &applied_listings[row.service_code];
        let served = listing
            .iter()
            .find(|quota| quota["QuotaCode"] == json!(row.quota_code))
            .unwrap_or_else(|| {
                panic!("case {case}: the applied listing publishes every published code")
            });
        assert_eq!(
            served["QuotaName"].as_str(),
            Some(row.quota_name),
            "case {case}: the applied listing names the same quota as the applied read, got \
             {served}"
        );
    }
}

/// RULE, the other half: a quota is published under exactly ONE code of its service, and a
/// quota whose own code no source states is published under none — which is what a row
/// borrowing a neighbour's facts would break.
#[tokio::test]
async fn a_published_quota_names_one_code_and_a_displaced_plane_names_none() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    let catalogs = catalogs(&caller).await;
    for row in BOUND {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let claimants = codes_publishing(&catalogs[row.service_code], row.quota_name);
        assert_eq!(
            claimants,
            vec![&row.quota_code.to_string()],
            "case {case}: {:?} is published under exactly one code, got {claimants:?}",
            row.quota_name
        );
    }

    for (service_code, quota_name) in DISPLACED {
        let claimants = codes_publishing(&catalogs[*service_code], quota_name);
        assert!(
            claimants.is_empty(),
            "case {service_code} {quota_name:?}: a quota whose own code no source states is \
             published under none, got {claimants:?}"
        );
    }

    // A guard on the table above, not on the emulator: the rows must span the shapes the
    // rule holds over, or the assertions would be one shape repeated.
    let services: std::collections::BTreeSet<&str> =
        BOUND.iter().map(|row| row.service_code).collect();
    let rates = BOUND.iter().filter(|row| row.period.is_some()).count();
    let fixed = BOUND.iter().filter(|row| !row.adjustable).count();
    let measured = BOUND.iter().filter(|row| row.unit != "None").count();
    let undescribed = BOUND.iter().filter(|row| row.description.is_none()).count();
    assert!(
        services.len() == 7
            && rates >= 2
            && rates < BOUND.len()
            && fixed >= 2
            && measured >= 1
            && undescribed >= 1,
        "case the pinned table: expected rows spanning every service code, both kinds of \
         window, both adjustabilities, a measured unit and a row with no stated sentence, got \
         {} services, {rates} rates, {fixed} fixed, {measured} measured and {undescribed} \
         undescribed of {} rows",
        services.len(),
        BOUND.len()
    );
}

/// RULE, as the client acts on it: an increase requested by a code is minted against the
/// quota that code publishes, and leaves the published default where it was — so a client
/// that read a limit by its code files its request against the same quota.
#[tokio::test]
async fn an_increase_by_code_is_minted_against_the_quota_that_code_publishes() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    for row in BOUND.iter().filter(|row| row.adjustable) {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        let desired = row.value + 1.0;

        let mut body = pair.clone();
        body["DesiredValue"] = json!(desired);
        let requested =
            caller.ok("RequestServiceQuotaIncrease", body).await["RequestedQuota"].clone();
        assert_eq!(
            (
                requested["QuotaCode"].as_str(),
                requested["QuotaName"].as_str(),
                requested["DesiredValue"].as_f64(),
            ),
            (
                Some(row.quota_code),
                Some(row.quota_name),
                Some(desired)
            ),
            "case {case}: an increase is minted against the quota published under the code it \
             names, got {requested}"
        );

        let after = caller.ok("GetAWSDefaultServiceQuota", pair).await["Quota"].clone();
        assert_eq!(
            (after["QuotaName"].as_str(), after["Value"].as_f64()),
            (Some(row.quota_name), Some(row.value)),
            "case {case}: the published default is unchanged by a request, got {after}"
        );
    }
}
