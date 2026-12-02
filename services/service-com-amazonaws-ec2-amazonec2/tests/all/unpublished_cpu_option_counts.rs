// SPDX-License-Identifier: CC0-1.0

//! How `RunInstances` REFUSES a CPU topology the instance type cannot be configured with,
//! over the wire the service speaks (`ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness).
//!
//! The rules under test:
//!
//! 1. A CPU count outside the counts the instance type publishes — "the number of cores that
//!    can be configured for the instance type" (`VCpuInfo$ValidCores`) and the threads per
//!    core it can be configured with (`$ValidThreadsPerCore`) — is refused
//!    `InvalidParameterValue`, in the sentence EC2 words that class with: the value it
//!    refused, the API member that carried it, the instance type that refused it and the
//!    counts that type does offer — `A value of <value> for <Member> is not a valid value for
//!    the <type> instance type. Valid values are [<counts>].`
//! 2. "The CPU options for the instance. Both the core count and threads per core must be
//!    specified in the request" (`CpuOptionsRequest`): a request naming ONE of the two counts
//!    is refused `InvalidParameterValue` with EC2's own sentence for that class — `When
//!    specifying CpuOptions you must specify both CoreCount and ThreadsPerCore.` — which
//!    carries no part of the request.
//!
//! And either way the launch mints nothing.
//!
//! The counts are not written here: each row reads the type's own published sets off
//! `DescribeInstanceTypes`, so these cases and the catalog cannot disagree about a type — and
//! the rows differ along what the rules generalise over: the instance type (one that offers a
//! single core count and two that offer several), WHICH member carries the refused count,
//! and whether the value sits above the largest published count or in a gap between two of
//! them.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    call, described_instance_type, elements, error_code, error_message,
    reported_instance_type_list,
};
use super::wire::{param, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The image every launch here names.
const AMI: &str = "ami-0123456789abcdef0";

/// The instance types the rows span: a burstable type that publishes ONE core count, a
/// general-purpose type that publishes two, and a compute type of another family that
/// publishes several — so no row's expectation is a fact of one published layout.
const TYPES: [&str; 3] = ["t3.micro", "m5.large", "c5.2xlarge"];

/// The API members a launch names its CPU topology with, as the model spells them
/// (`smithy_query(query="shape",shape="CpuOptionsRequest")`), and the request field each one
/// arrives in.
const CORE_COUNT: (&str, &str) = ("CoreCount", "CpuOptions.CoreCount");
const THREADS_PER_CORE: (&str, &str) = ("ThreadsPerCore", "CpuOptions.ThreadsPerCore");

/// The counts `DescribeInstanceTypes` publishes for `instance_type`: the core counts it can
/// be configured with and the threads per core it can run.
async fn published_counts(
    router: &MultiServiceRouter,
    case: &str,
    instance_type: &str,
) -> (Vec<i64>, Vec<i64>) {
    let body = described_instance_type(case, router, REGION, instance_type).await;
    let numbers = |path: &[&str]| -> Vec<i64> {
        reported_instance_type_list(case, &body, path)
            .iter()
            .filter_map(|value| value.parse::<i64>().ok())
            .collect()
    };
    let cores = numbers(&["vCpuInfo", "validCores"]);
    let threads = numbers(&["vCpuInfo", "validThreadsPerCore"]);
    assert!(
        !cores.is_empty() && !threads.is_empty(),
        "case {case:?}: {instance_type} must publish the counts it can be configured with, got \
         cores {cores:?} and threads {threads:?}"
    );
    (cores, threads)
}

/// The sentence EC2 words rule 1 with, built from the request's own value and the type's
/// published counts.
fn unpublished_count_message(
    member: &str,
    instance_type: &str,
    refused: i64,
    published: &[i64],
) -> String {
    format!(
        "A value of {refused} for {member} is not a valid value for the {instance_type} \
         instance type. Valid values are [{}].",
        published
            .iter()
            .map(i64::to_string)
            .collect::<Vec<String>>()
            .join(", ")
    )
}

/// One launch of `instance_type` carrying `options`, as `(status, body)`.
async fn launch(
    router: &MultiServiceRouter,
    instance_type: &str,
    options: &[Param],
) -> (u16, String) {
    let mut params = vec![
        param("ImageId", AMI),
        param("InstanceType", instance_type),
        param("MinCount", "1"),
        param("MaxCount", "1"),
    ];
    params.extend_from_slice(options);
    call(router, REGION, "RunInstances", &params).await
}

/// Every instance the account holds, so a refused launch can be shown to have minted none.
async fn instance_ids(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, body) = call(router, REGION, "DescribeInstances", &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must succeed, got {status} with body {body}"
    );
    elements(&body, "instanceId")
}

/// The count a type does NOT publish that sits in a GAP between two it does, when the
/// published set has one.
fn gap_in(published: &[i64]) -> Option<i64> {
    let largest = published.last().copied().unwrap_or_default();
    (1..largest).find(|count| !published.contains(count))
}

#[tokio::test]
async fn a_cpu_count_the_instance_type_does_not_publish_is_refused_in_aws_words() {
    for instance_type in TYPES {
        let (router, _engine) = super::ec2_query::emulator();
        let case = format!("the published counts of {instance_type}");
        let (cores, threads) = published_counts(&router, &case, instance_type).await;
        let largest_core = cores.last().copied().unwrap_or_default();
        let most_threads = threads.last().copied().unwrap_or_default();
        let offered_core = largest_core;
        let offered_threads = most_threads;

        // One row: the count that is refused, the member it arrives in and the counts the
        // type publishes for that member — one value past the largest published count of each
        // member, and one sitting in a gap of the core counts where the type leaves one.
        struct UnpublishedRow {
            case: String,
            member: (&'static str, &'static str),
            published: Vec<i64>,
            refused: i64,
        }

        let mut rows: Vec<UnpublishedRow> = vec![
            UnpublishedRow {
                case: format!("one core above the {largest_core} {instance_type} offers"),
                member: CORE_COUNT,
                published: cores.clone(),
                refused: largest_core + 1,
            },
            UnpublishedRow {
                case: format!("one thread per core above the {most_threads} it runs"),
                member: THREADS_PER_CORE,
                published: threads.clone(),
                refused: most_threads + 1,
            },
        ];
        if let Some(gap) = gap_in(&cores) {
            rows.push(UnpublishedRow {
                case: format!("{gap} cores, between two counts {instance_type} publishes"),
                member: CORE_COUNT,
                published: cores.clone(),
                refused: gap,
            });
        }

        for UnpublishedRow {
            case,
            member: (member, field),
            published,
            refused,
        } in rows
        {
            // Both counts are always named, so the row under test is the ONE count the type
            // does not offer: the other member carries a count it does.
            let options = if field == CORE_COUNT.1 {
                vec![
                    param(field, &refused.to_string()),
                    param(THREADS_PER_CORE.1, &offered_threads.to_string()),
                ]
            } else {
                vec![
                    param(CORE_COUNT.1, &offered_core.to_string()),
                    param(field, &refused.to_string()),
                ]
            };
            let (status, body) = launch(&router, instance_type, &options).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "InvalidParameterValue",
                "case {case:?}: expected InvalidParameterValue, got {code:?} in {body}"
            );
            let expected = unpublished_count_message(member, instance_type, refused, &published);
            let message = error_message(&body);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal {expected:?}, got {message:?}"
            );
            let minted = instance_ids(&router, &case).await;
            assert!(
                minted.is_empty(),
                "case {case:?}: a refused launch mints no instance, got {minted:?}"
            );
        }

        // THE OTHER SIDE OF THE SAME BOUND: every count the type DOES publish is accepted, so
        // the refusal above is the published set rather than a rejection of the member.
        let case = format!("{instance_type} launched on the counts it publishes");
        let (status, body) = launch(
            &router,
            instance_type,
            &[
                param(CORE_COUNT.1, &offered_core.to_string()),
                param(THREADS_PER_CORE.1, &offered_threads.to_string()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a launch on {offered_core} cores and {offered_threads} threads per \
             core must be served, got {status} with body {body}"
        );
    }
}

#[tokio::test]
async fn a_cpu_options_naming_one_count_without_the_other_is_refused_in_aws_words() {
    // The sentence is entirely fixed text: it names the two members a caller must supply and
    // nothing of the request, so every row below expects the same one.
    const BOTH_COUNTS_MESSAGE: &str =
        "When specifying CpuOptions you must specify both CoreCount and ThreadsPerCore.";

    for instance_type in TYPES {
        let (router, _engine) = super::ec2_query::emulator();
        let case = format!("the counts of {instance_type}");
        let (cores, threads) = published_counts(&router, &case, instance_type).await;
        let core_count = cores.first().copied().unwrap_or_default();
        let threads_per_core = threads.first().copied().unwrap_or_default();

        // Each half of the member in turn: a request naming only the cores, and one naming
        // only the threads per core — both counts the type DOES publish, so what is refused is
        // the missing half rather than the value.
        for (case, options) in [
            (
                format!("{instance_type} with {core_count} cores and no threads per core"),
                vec![param(CORE_COUNT.1, &core_count.to_string())],
            ),
            (
                format!("{instance_type} with {threads_per_core} threads per core and no cores"),
                vec![param(THREADS_PER_CORE.1, &threads_per_core.to_string())],
            ),
        ] {
            let (status, body) = launch(&router, instance_type, &options).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "InvalidParameterValue",
                "case {case:?}: expected InvalidParameterValue, got {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message, BOTH_COUNTS_MESSAGE,
                "case {case:?}: expected the refusal {BOTH_COUNTS_MESSAGE:?}, got {message:?}"
            );
            let minted = instance_ids(&router, &case).await;
            assert!(
                minted.is_empty(),
                "case {case:?}: a refused launch mints no instance, got {minted:?}"
            );
        }
    }
}
