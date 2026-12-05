// SPDX-License-Identifier: CC0-1.0

//! The OPERATING-SYSTEM metrics the enhanced-health agent reports for one of an
//! environment's instances — `SingleInstanceHealth$System`, "operating system
//! metrics from the instance".
//!
//! `SystemStatus` is "CPU utilization and load average metrics for an Amazon EC2
//! instance": its `CPUUtilization` members are each the "percentage of time that
//! the CPU has spent in the `<state>` state over the last 10 seconds" and its
//! `LoadAverage` is "load average in the last 1-minute, 5-minute, and 15-minute
//! periods" (`smithy_query(query="shape", shape="SystemStatus")`,
//! `shape="CPUUtilization"`).
//!
//! They are MEASURED, from the one thing that runs on the instance: the
//! environment's own application process, which the environment plane runs for
//! every request the published address receives and times around that run
//! ([`super::served_requests::ServedAnswer::took`]). So the time the instance
//! spent busy inside a window is the time it spent running the application in
//! it, and:
//!
//! * the CPU utilisation over the metrics slice is that busy time as a share of
//!   the slice, in the state the application runs in — `User`, since the
//!   application is user code — with the rest of the slice `Idle`;
//! * each load average is the busy time in its period divided by the period,
//!   which is the average number of runnable processes over it.
//!
//! WHICH members a platform reports is the model's own: `Nice`, `System`,
//! `IOWait`, `IRQ` and `SoftIRQ` are "available on Linux environments only" and
//! `Privileged` is "available on Windows environments only", so the set reported
//! follows the platform version the environment runs ([`InstanceOperatingSystem`])
//! rather than being the same everywhere. A state nothing on the instance spends
//! time in is reported as the zero share it measured, which is a measurement and
//! not a guess: the only process on this instance is the application.
//!
//! An instance that has answered no request inside a window was idle through it,
//! which is what the numbers then say.

use super::*;

use crate::ops::types::{CPUUtilization, SystemStatus};

/// The periods `SystemStatus$LoadAverage` reports, in the documented order: "load
/// average in the last 1-minute, 5-minute, and 15-minute periods".
pub const LOAD_AVERAGE_PERIODS: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
];

/// How many decimals a reported share carries.
///
/// CHOSEN: the model bounds none of these values, and a share computed from a
/// clock has more digits than a metric is reported with; two decimals is what a
/// percentage and a load average are published to.
const REPORTED_DECIMALS: f64 = 100.0;

/// The highest percentage any one CPU state can have spent of the slice, which
/// is all of it.
const FULL_SHARE: f64 = 100.0;

/// WHICH operating system an environment's instances run, which is what decides
/// the `CPUUtilization` members reported for them (the model marks some of them
/// Linux-only and one Windows-only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceOperatingSystem {
    /// A Linux platform version, which is every solution stack of this service's
    /// catalog that is not a Windows Server one.
    Linux,
    /// A Windows Server platform version (`IIS … running on 64bit Windows
    /// Server …`, as this service's platform catalog names those branches).
    Windows,
}

/// The label a Windows platform version's operating system carries, as this
/// service's published platform catalog names it (`64bit Windows Server 2022`,
/// so [`SolutionStack::operating_system`] answers `Windows Server`).
const WINDOWS_PLATFORM_LABEL: &str = "windows";

impl InstanceOperatingSystem {
    /// The operating system named by `operating_system`, which is the name this
    /// service publishes a platform version's operating system under
    /// ([`SolutionStack::operating_system`], read off the platform branch:
    /// `Windows Server`, `Amazon Linux`).
    ///
    /// A platform version this service's catalog does not publish — a CUSTOM one
    /// — is judged on whatever name the environment carries, and an environment
    /// naming no platform version at all runs Linux, which is the operating
    /// system this emulator runs the application on.
    pub fn of(operating_system: Option<&str>) -> Self {
        match operating_system
            .unwrap_or_default()
            .to_ascii_lowercase()
            .contains(WINDOWS_PLATFORM_LABEL)
        {
            true => Self::Windows,
            false => Self::Linux,
        }
    }
}

/// `value` as a reported share: non-negative and rounded to
/// [`REPORTED_DECIMALS`].
fn reported(value: f64) -> f64 {
    (value.max(0.0) * REPORTED_DECIMALS).round() / REPORTED_DECIMALS
}

impl Environment {
    /// The operating system this environment's instances run.
    ///
    /// Resolved through the published platform catalog — the platform version
    /// this environment runs, by either of the two forms it reports it in
    /// ([`named_platform_version`]), whose own branch names the operating system
    /// ([`SolutionStack::operating_system`]) — so this reading and the one
    /// `DescribePlatformVersion` reports cannot drift. A platform version the
    /// catalog does not publish leaves the name the environment carries as the
    /// only statement of it.
    fn instance_operating_system(&self) -> InstanceOperatingSystem {
        let published = named_platform_version(
            &self.region,
            self.solution_stack_name.as_deref(),
            self.platform_arn.as_deref(),
        )
        .and_then(|version| {
            version
                .stack
                .operating_system()
                .map(|(name, _version)| name)
        });
        InstanceOperatingSystem::of(published.or(self.solution_stack_name.as_deref()))
    }

    /// "Operating system metrics from the instance" — the `SystemStatus` the
    /// health agent reports for each of this environment's instances.
    ///
    /// Every environment's instances run the same application for the same
    /// traffic, so the reading is the environment's and each of its instances
    /// reports it.
    pub fn system_status(&self) -> SystemStatus {
        SystemStatus {
            cpu_utilization: Some(self.cpu_utilization()),
            // "Load average in the last 1-minute, 5-minute, and 15-minute
            // periods", in that order.
            load_average: Some(
                LOAD_AVERAGE_PERIODS
                    .into_iter()
                    .map(|period| self.load_average_over(period))
                    .collect(),
            ),
        }
    }

    /// The average number of runnable processes over `period`: the time the
    /// instance spent running the application in it, over the period itself.
    fn load_average_over(&self, period: Duration) -> f64 {
        let seconds = period.as_secs_f64();
        if seconds <= 0.0 {
            return 0.0;
        }
        reported(self.busy_within(period).as_secs_f64() / seconds)
    }

    /// "Percentage of time that the CPU has spent in the `<state>` state over
    /// the last 10 seconds", for each state the environment's platform reports.
    ///
    /// The slice is the one the application metrics beside it cover
    /// ([`METRICS_DURATION_SECONDS`], the model's own "most recent time slice of
    /// 10 seconds"), so the two halves of one instance's report are about the
    /// same ten seconds.
    fn cpu_utilization(&self) -> CPUUtilization {
        let slice = Duration::from_secs(u64::try_from(METRICS_DURATION_SECONDS).unwrap_or(10));
        let share = match slice.as_secs_f64() > 0.0 {
            true => (self.busy_within(slice).as_secs_f64() / slice.as_secs_f64()) * FULL_SHARE,
            false => 0.0,
        };
        // The application is USER code, so the time the instance was busy is
        // time in the `User` state, and the rest of the slice was idle. A
        // process can be running for no longer than the slice itself.
        let user = reported(share.min(FULL_SHARE));
        let idle = reported(FULL_SHARE - user);
        // The states nothing on this instance spends time in: measured zero, in
        // the members the environment's own platform reports them in.
        let none = Some(0.0);
        match self.instance_operating_system() {
            InstanceOperatingSystem::Linux => CPUUtilization {
                user: Some(user),
                nice: none,
                system: none,
                idle: Some(idle),
                io_wait: none,
                irq: none,
                soft_irq: none,
                // "Available on Windows environments only."
                privileged: None,
            },
            InstanceOperatingSystem::Windows => CPUUtilization {
                user: Some(user),
                // "Available on Linux environments only."
                nice: None,
                system: None,
                idle: Some(idle),
                io_wait: None,
                irq: None,
                soft_irq: None,
                privileged: none,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: which `CPUUtilization` members are reported follows the platform
    /// version the environment runs — the model marks `Nice`, `System`,
    /// `IOWait`, `IRQ` and `SoftIRQ` Linux-only and `Privileged` Windows-only.
    #[test]
    fn the_reported_cpu_states_follow_the_platform() {
        // The rows span what the reading generalises over: the operating system
        // names this service's own catalog publishes, both Windows Server
        // spellings, and a platform version naming none.
        let rows: &[(&str, Option<&str>, InstanceOperatingSystem)] = &[
            (
                "a Linux platform",
                Some("Amazon Linux 2023"),
                InstanceOperatingSystem::Linux,
            ),
            (
                "a Windows Server platform",
                Some("Windows Server 2022"),
                InstanceOperatingSystem::Windows,
            ),
            (
                "a Windows Server Core platform",
                Some("Windows Server Core 2019"),
                InstanceOperatingSystem::Windows,
            ),
            (
                "a solution stack name the catalog does not publish",
                Some("64bit Windows Server 2016 v2.2.0 running IIS 10.0"),
                InstanceOperatingSystem::Windows,
            ),
            (
                "a platform version naming no operating system",
                None,
                InstanceOperatingSystem::Linux,
            ),
        ];
        for (case, operating_system, expected) in rows {
            let read = InstanceOperatingSystem::of(*operating_system);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
        // And every platform version the catalog publishes is read through the
        // operating system IT names, so the two readings cannot drift.
        for stack in SOLUTION_STACKS {
            let (name, _version) = stack
                .operating_system()
                .unwrap_or_else(|| panic!("every published branch names an operating system"));
            let read = InstanceOperatingSystem::of(Some(name));
            let expected = match name.to_ascii_lowercase().contains(WINDOWS_PLATFORM_LABEL) {
                true => InstanceOperatingSystem::Windows,
                false => InstanceOperatingSystem::Linux,
            };
            assert_eq!(
                read, expected,
                "case {name:?}: expected {expected:?} for the published operating system, got \
                 {read:?}"
            );
        }
    }

    /// RULE: a share is reported as a non-negative number of two decimals.
    #[test]
    fn a_reported_share_is_rounded_and_never_negative() {
        let rows: &[(&str, f64, f64)] = &[
            ("zero", 0.0, 0.0),
            ("a whole share", 100.0, 100.0),
            ("a third of a share", 1.0 / 3.0, 0.33),
            ("rounded up", 0.005, 0.01),
            ("a negative reading", -1.0, 0.0),
        ];
        for (case, value, expected) in rows {
            let got = reported(*value);
            assert_eq!(
                got, *expected,
                "case {case:?}: expected {expected}, got {got}"
            );
        }
    }
}
