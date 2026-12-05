// SPDX-License-Identifier: CC0-1.0

//! `SingleInstanceHealth$System` — "operating system metrics from the instance" —
//! as `DescribeInstancesHealth` reports it, over the service's awsQuery HTTP
//! surface.
//!
//! RULE: `AttributeNames` "specif[ies] the response elements you wish to
//! receive" and `All` asks for every one of them, so a request naming `System`
//! or `All` is answered with a `SystemStatus` for every instance the environment
//! is made of: its `CPUUtilization`, whose members are each the "percentage of
//! time that the CPU has spent in the `<state>` state over the last 10 seconds",
//! and its `LoadAverage`, the "load average in the last 1-minute, 5-minute, and
//! 15-minute periods" (`smithy_query(query="shape", shape="SystemStatus")`,
//! `shape="CPUUtilization"`). A request that asks for neither is answered no
//! `System` at all, as for every other selectable attribute.
//!
//! The numbers are MEASURED from the one thing that runs on the instance — the
//! application process the environment plane runs for every request the
//! published address receives — so an instance nothing has dialled reports an
//! idle CPU, and one whose application has answered requests reports the share
//! of the slice it spent running them. WHICH `CPUUtilization` members a platform
//! reports is the model's own: five of them are "available on Linux environments
//! only" and `Privileged` is "available on Windows environments only".
//!
//! The bundle, its probe server and the launch that deploys it are
//! `running_application_process.rs`'s, which owns one copy of each in this same
//! test binary.

use crate::lifecycle::{wait_for_status, Answer, Emulator};
use crate::running_application_process::{answered, launched, published};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application the platform rows are launched under, and its one version.
const APPLICATION: &str = "system-metrics-app";
/// See [`APPLICATION`].
const VERSION: &str = "v1";

/// The `CPUUtilization` members the model marks "available on Linux environments
/// only", read straight off its own documentation
/// (`smithy_query(query="shape", shape="CPUUtilization")`).
const LINUX_ONLY_MEMBERS: &[&str] = &["Nice", "System", "IOWait", "IRQ", "SoftIRQ"];

/// The member it marks "available on Windows environments only".
const WINDOWS_ONLY_MEMBER: &str = "Privileged";

/// The members every platform reports: the state the application's own code runs
/// in, and the idle one.
const EVERY_PLATFORM_MEMBERS: &[&str] = &["User", "Idle"];

/// How many periods `LoadAverage` reports — "the last 1-minute, 5-minute, and
/// 15-minute periods".
const LOAD_AVERAGE_PERIODS: usize = 3;

/// The highest percentage a CPU state can have spent of the slice.
const FULL_SHARE: f64 = 100.0;

/// One platform an environment runs on, and the `CPUUtilization` members its
/// instances report.
struct PlatformRow {
    case: &'static str,
    environment: &'static str,
    /// A fragment of the `SolutionStackName` that picks a platform version of
    /// this operating system out of the service's own published catalog — the
    /// name is where this service states which operating system a platform
    /// version runs.
    stack_names: &'static str,
    /// The members the model marks available on that platform's operating
    /// system.
    only: &'static [&'static str],
    /// And the ones it marks available on the other one.
    not: &'static [&'static str],
}

/// The rows: a Linux platform version and a Windows Server one, which is the
/// whole of what the model's own availability notes distinguish.
const PLATFORM_ROWS: &[PlatformRow] = &[
    PlatformRow {
        case: "a Linux platform version",
        environment: "system-linux",
        stack_names: "Amazon Linux",
        only: LINUX_ONLY_MEMBERS,
        not: &[WINDOWS_ONLY_MEMBER],
    },
    PlatformRow {
        case: "a Windows Server platform version",
        environment: "system-windows",
        stack_names: "Windows Server",
        only: &[WINDOWS_ONLY_MEMBER],
        not: LINUX_ONLY_MEMBERS,
    },
];

/// One `AttributeNames` selection, and whether the entries it is answered with
/// carry `System`.
struct SelectionRow {
    case: &'static str,
    /// The `AttributeNames` members sent, in order.
    names: &'static [&'static str],
    /// Whether `System` must be reported for the selection.
    system: bool,
}

/// The rows: every way a client can ask for the attribute, and the ways it does
/// not.
const SELECTION_ROWS: &[SelectionRow] = &[
    SelectionRow {
        case: "All asks for every attribute",
        names: &["All"],
        system: true,
    },
    SelectionRow {
        case: "System on its own",
        names: &["System"],
        system: true,
    },
    SelectionRow {
        case: "System beside another attribute",
        names: &["HealthStatus", "System"],
        system: true,
    },
    SelectionRow {
        case: "All beside another attribute",
        names: &["ApplicationMetrics", "All"],
        system: true,
    },
    SelectionRow {
        case: "another attribute on its own",
        names: &["ApplicationMetrics"],
        system: false,
    },
    SelectionRow {
        case: "no attribute at all",
        names: &[],
        system: false,
    },
];

/// Create the fixture application and one version of it, with no source bundle
/// to process — the platform rows assert what the REPORT carries, not what an
/// application answered.
async fn application(emulator: &Emulator, case: &str) {
    for (action, params) in [
        ("CreateApplication", vec![("ApplicationName", APPLICATION)]),
        (
            "CreateApplicationVersion",
            vec![
                ("ApplicationName", APPLICATION),
                ("VersionLabel", VERSION),
                ("SourceBundle.S3Bucket", "system-bundles"),
                ("SourceBundle.S3Key", "app.zip"),
            ],
        ),
    ] {
        let answer = emulator.call(action, &params).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200 from {action}, got {} and body {}",
            answer.status, answer.body
        );
    }
}

/// `DescribeInstancesHealth` for `environment`, asking for `names`.
async fn instances_health(
    emulator: &Emulator,
    case: &str,
    environment: &str,
    names: &[&str],
) -> Answer {
    let mut params: Vec<(String, String)> = vec![(
        "EnvironmentName".to_string(),
        environment.to_string(),
    )];
    for (at, name) in names.iter().enumerate() {
        params.push((
            format!("AttributeNames.member.{}", at + 1),
            (*name).to_string(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let answer = emulator
        .call("DescribeInstancesHealth", &borrowed)
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from DescribeInstancesHealth, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// Hold one entry's `CPUUtilization` and `LoadAverage` to the rule, and hand back
/// the `User` share it reported.
fn assert_system(case: &str, entry: &Answer, only: &[&str], not: &[&str]) -> f64 {
    let share = |member: &str| -> Option<f64> {
        entry
            .value(&format!("System/CPUUtilization/{member}"))
            .map(|value| {
                value.parse::<f64>().unwrap_or_else(|failure| {
                    panic!(
                        "case {case:?}: expected {member} to be a percentage, got {value:?} \
                         ({failure})"
                    )
                })
            })
    };
    for member in EVERY_PLATFORM_MEMBERS.iter().chain(only) {
        let reported = share(member);
        let reported = reported.unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the {member} share of the slice, got {}",
                entry.body
            )
        });
        assert!(
            (0.0..=FULL_SHARE).contains(&reported),
            "case {case:?}: expected {member} within 0..=100 percent of the slice, got {reported}"
        );
    }
    for member in not {
        assert!(
            share(member).is_none(),
            "case {case:?}: {member} is not available on this platform's operating system, got {}",
            entry.body
        );
    }
    let user = share("User").unwrap_or_default();
    let idle = share("Idle").unwrap_or_default();
    // The slice is accounted for: what the instance spent running the
    // application, and the rest of it idle.
    assert!(
        (user + idle - FULL_SHARE).abs() < 0.5,
        "case {case:?}: expected the busy and idle shares to account for the slice, got \
         {user} and {idle}"
    );

    // "Load average in the last 1-minute, 5-minute, and 15-minute periods":
    // three numbers, each an average number of runnable processes.
    let load = entry.values_at("System/LoadAverage/member");
    assert_eq!(
        load.len(),
        LOAD_AVERAGE_PERIODS,
        "case {case:?}: expected the 1-, 5- and 15-minute load averages, got {load:?}"
    );
    for value in &load {
        let average = value.parse::<f64>().unwrap_or_else(|failure| {
            panic!("case {case:?}: expected a load average, got {value:?} ({failure})")
        });
        assert!(
            average >= 0.0,
            "case {case:?}: expected a load average of 0 or more, got {average}"
        );
    }
    user
}

/// RULE: a request naming `System` or `All` is answered a `SystemStatus` for
/// every instance the environment is made of, carrying the CPU shares and the
/// three load averages, with the members the environment's own platform reports
/// them in; one naming neither is answered no `System` at all.
#[tokio::test]
async fn an_instance_reports_the_operating_system_metrics_its_platform_publishes() {
    let emulator = Emulator::new();
    application(&emulator, "setup").await;

    for row in PLATFORM_ROWS {
        let solution_stack = eb::state::SOLUTION_STACKS
            .iter()
            .map(eb::state::SolutionStack::name)
            .find(|name| name.contains(row.stack_names))
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the service publishes a platform version naming {:?}",
                    row.case, row.stack_names
                )
            });
        let launched = emulator
            .call(
                "CreateEnvironment",
                &[
                    ("ApplicationName", APPLICATION),
                    ("EnvironmentName", row.environment),
                    ("VersionLabel", VERSION),
                    ("SolutionStackName", solution_stack.as_str()),
                    // Several instances, so the report is held for each of them
                    // rather than for one.
                    ("OptionSettings.member.1.Namespace", "aws:autoscaling:asg"),
                    ("OptionSettings.member.1.OptionName", "MinSize"),
                    ("OptionSettings.member.1.Value", "2"),
                ],
            )
            .await;
        assert_eq!(
            launched.status, 200,
            "case {:?}: expected 200 from CreateEnvironment, got {} and body {}",
            row.case, launched.status, launched.body
        );
        wait_for_status(
            &emulator,
            row.case,
            row.environment,
            eb::state::STATUS_READY,
        )
        .await;

        for selection in SELECTION_ROWS {
            let case = format!("{}: {}", row.case, selection.case);
            let health = instances_health(&emulator, &case, row.environment, selection.names).await;
            let entries = health.elements_at("InstanceHealthList/member");
            assert_eq!(
                entries.len(),
                2,
                "case {case:?}: expected one entry per instance of the environment, got {}",
                health.body
            );
            for entry in &entries {
                if !selection.system {
                    assert!(
                        entry.value("System/CPUUtilization/User").is_none()
                            && entry.values_at("System/LoadAverage/member").is_empty(),
                        "case {case:?}: a selection that does not ask for System is answered \
                         none, got {}",
                        entry.body
                    );
                    continue;
                }
                let user = assert_system(&case, entry, row.only, row.not);
                // Nothing has dialled this environment, so its instance ran the
                // application for none of the slice.
                assert_eq!(
                    user, 0.0,
                    "case {case:?}: an instance nothing dialled spent none of the slice running \
                     the application, got {user} in {}",
                    entry.body
                );
            }
        }
    }
}

/// RULE: the shares are MEASURED from the application the instance runs, so an
/// environment whose application has just answered requests reports a non-zero
/// share of the slice spent running them — the same reading
/// `ApplicationMetrics` counts those requests in.
#[tokio::test]
async fn the_cpu_share_measures_the_application_the_instance_ran() {
    let case = "a dialled environment";
    let environment = "system-measured";
    let emulator = Emulator::with_object_storage();
    published(&emulator, case, "v-measured", &[]).await;
    launched(&emulator, case, environment, "v-measured", &[]).await;

    // Three requests the application itself answers, so the instance has really
    // run it — the dial waits for the application's own answer rather than for
    // any duration.
    for at in 0..3 {
        let served = answered(&emulator, case, environment, "/").await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected the application to answer request {at}, got {} and body {}",
            served.status, served.body
        );
    }

    let health = instances_health(&emulator, case, environment, &["All"]).await;
    let entry = health
        .elements_at("InstanceHealthList/member")
        .pop()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected an entry for the environment's instance, got {}", health.body)
        });
    let user = assert_system(case, &entry, LINUX_ONLY_MEMBERS, &[WINDOWS_ONLY_MEMBER]);
    assert!(
        user > 0.0,
        "case {case:?}: the instance ran the application for part of the slice, so its User \
         share is more than none, got {user} in {}",
        entry.body
    );
    // The requests the share was measured from are the ones the metrics beside
    // it counted, over the same slice.
    let counted = entry
        .value("ApplicationMetrics/RequestCount")
        .unwrap_or_default()
        .parse::<u32>()
        .unwrap_or_default();
    assert!(
        counted > 0,
        "case {case:?}: expected the requests the application answered to be counted beside the \
         share measured from them, got {}",
        entry.body
    );
}
