// SPDX-License-Identifier: CC0-1.0

//! Which APPLICATION PROCESS answers at a published address once
//! `SwapEnvironmentCNAMEs` has moved the names.
//!
//! The rule under test: the `CNAME` an environment publishes is a NAME, served by
//! whichever environment carries it NOW, while the `EndpointURL` beside it is the
//! address that environment itself is served at — so exchanging the two names
//! exchanges which environment's running web process answers at each of them, and
//! nothing else: neither environment's own address moves, each goes on reaching its
//! own process, that process is not replaced (it answers with the identity it
//! minted when it started), and each environment goes on reporting a health colour
//! and a status a running environment reports.
//!
//! That combination is what tells a swap of the names from a redeploy: a redeploy
//! would reach the instances and start a new process, so a NEW identity would
//! answer; a swap reaches neither.
//!
//! The table spans what the rule generalises over: which published member is
//! dialled, which environment published it, the phase (before the swap, after it,
//! and after the inverse swap), and — across the two swaps — whether the pair was
//! selected by `EnvironmentName` or by `EnvironmentId`. Every address dialled is the
//! string the API published, with no credential of any kind, and every answer is
//! the deployed application's own.
//!
//! The bundle, the probe server it starts and the launch are
//! `running_application_process.rs`'s, which owns one copy of each in this same
//! test binary; the control-plane half of the exchange is
//! `swap_environment_cnames.rs`'s subject.

use std::time::{Duration, Instant};

use crate::lifecycle::{Answer, Emulator, POLL_INTERVAL};
use crate::running_application_process::{launched, published};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The two environments the suite launches, each deploying a bundle of its own —
/// also their CNAME prefixes.
const BLUE: &str = "swap-boot-blue";
/// See [`BLUE`].
const GREEN: &str = "swap-boot-green";

/// How long an address is given to be answered by the deployed application, and how
/// often it is looked at again. GENEROUS: it bounds nothing this suite asserts, it
/// only stops an address that never answers from hanging the target, and the wait is
/// for the CONDITION (an answer of the application's) rather than for a duration.
const ANSWER_DEADLINE: Duration = Duration::from_secs(180);

/// The statuses this emulator renders ITSELF for a request no run of the
/// application answered — an address with nothing behind it, and one whose serving
/// did not finish inside the span the socket allows. Neither is an answer of the
/// application's, so a dial looks again past them.
const NOT_THE_APPLICATIONS: &[u16] = &[502, 504];

/// The statuses a RUNNING environment reports while its names are exchanged:
/// "Ready: Environment is available to have an action performed on it", and the
/// status an environment an operation is being applied to reports.
const RUNNING_STATUSES: &[&str] = &[eb::state::STATUS_READY, eb::state::STATUS_UPDATING];

/// WHICH published member a row dials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    /// `CNAME`, "the URL to the CNAME for this environment" — the NAME a swap
    /// moves between two environments.
    Cname,
    /// `EndpointURL`, the address the environment itself is served at, which no
    /// swap moves.
    Endpoint,
}

impl Member {
    /// The `EnvironmentDescription` member this address was published as.
    fn member(self) -> &'static str {
        match self {
            Self::Cname => "CNAME",
            Self::Endpoint => "EndpointURL",
        }
    }
}

/// One dial: the address published for `of` as `member`, and the environment whose
/// application process must answer at it in this phase.
struct Row {
    case: &'static str,
    member: Member,
    /// The environment that published the address dialled.
    of: &'static str,
    /// The environment whose running process must answer there.
    answered_by: &'static str,
}

/// Before any swap: every published address reaches the environment that published
/// it.
const BEFORE_ROWS: &[Row] = &[
    Row {
        case: "the name blue publishes reaches blue's process",
        member: Member::Cname,
        of: BLUE,
        answered_by: BLUE,
    },
    Row {
        case: "the name green publishes reaches green's process",
        member: Member::Cname,
        of: GREEN,
        answered_by: GREEN,
    },
    Row {
        case: "blue's own address reaches blue's process",
        member: Member::Endpoint,
        of: BLUE,
        answered_by: BLUE,
    },
    Row {
        case: "green's own address reaches green's process",
        member: Member::Endpoint,
        of: GREEN,
        answered_by: GREEN,
    },
];

/// After the names have been exchanged: each NAME is answered by the other
/// environment's process, and each environment's own address still by its own.
const SWAPPED_ROWS: &[Row] = &[
    Row {
        case: "the name blue published now reaches green's process",
        member: Member::Cname,
        of: BLUE,
        answered_by: GREEN,
    },
    Row {
        case: "the name green published now reaches blue's process",
        member: Member::Cname,
        of: GREEN,
        answered_by: BLUE,
    },
    Row {
        case: "blue's own address still reaches blue's process",
        member: Member::Endpoint,
        of: BLUE,
        answered_by: BLUE,
    },
    Row {
        case: "green's own address still reaches green's process",
        member: Member::Endpoint,
        of: GREEN,
        answered_by: GREEN,
    },
];

/// Call `action`, failing the named case unless it answered 200.
async fn ok(emulator: &Emulator, case: &str, action: &str, params: &[(&str, &str)]) -> Answer {
    let answer = emulator.call(action, params).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from {action}, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// What `DescribeEnvironments` reports for `environment_name`.
async fn described(emulator: &Emulator, case: &str, environment_name: &str) -> Answer {
    ok(
        emulator,
        case,
        "DescribeEnvironments",
        &[("EnvironmentNames.member.1", environment_name)],
    )
    .await
}

/// One reported member of that environment.
async fn reported(emulator: &Emulator, case: &str, environment_name: &str, member: &str) -> String {
    described(emulator, case, environment_name)
        .await
        .expect(&format!("Environments/member/{member}"), case)
        .to_string()
}

/// The address published for `environment_name` as `member` — the only thing the
/// dials below know.
async fn published_address(
    emulator: &Emulator,
    case: &str,
    environment_name: &str,
    member: Member,
) -> String {
    reported(emulator, case, environment_name, member.member()).await
}

/// The identity the process answering at `address` minted when it STARTED, read at
/// the probe's `/boot` — a value a request can only see again if it reached the
/// same process.
///
/// The address is dialled exactly as the API published it, with no credential, and
/// looked at again until the APPLICATION has answered or [`ANSWER_DEADLINE`] has
/// passed.
async fn boot_at(emulator: &Emulator, case: &str, address: &str) -> String {
    let url = format!("http://{address}/boot");
    let deadline = Instant::now() + ANSWER_DEADLINE;
    loop {
        let answered = emulator.get_url(&url).await;
        if !NOT_THE_APPLICATIONS.contains(&answered.status) || Instant::now() >= deadline {
            assert_eq!(
                answered.status, 200,
                "case {case:?}: expected {url} to be answered by the deployed application, got \
                 {} and body {}",
                answered.status, answered.body
            );
            let report: serde_json::Value =
                serde_json::from_str(&answered.body).unwrap_or_else(|failure| {
                    panic!(
                        "case {case:?}: expected the application's own report at {url}, got {:?} \
                         ({failure})",
                        answered.body
                    )
                });
            return report
                .get("boot")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a process identity at {url}, got {report}")
                })
                .to_string();
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Hold one table to the rule: at each row's published address, the process of the
/// environment that row names must answer — identified by the identity it minted at
/// start, so an answer from any other process (or from a restarted one) fails here.
async fn assert_rows(
    emulator: &Emulator,
    phase: &str,
    rows: &[Row],
    addresses: &[((&str, Member), String)],
    booted: &[(&str, String)],
) {
    for row in rows {
        let case = format!("{phase}: {}", row.case);
        let address = addresses
            .iter()
            .find(|((of, member), _)| *of == row.of && *member == row.member)
            .map(|(_, address)| address.clone())
            .unwrap_or_else(|| {
                panic!("case {case:?}: no published {} for {}", row.member.member(), row.of)
            });
        let expected = booted
            .iter()
            .find(|(environment, _)| *environment == row.answered_by)
            .map(|(_, boot)| boot.clone())
            .unwrap_or_else(|| panic!("case {case:?}: no process identity for {}", row.answered_by));
        let answering = boot_at(emulator, &case, &address).await;
        assert_eq!(
            answering, expected,
            "case {case:?}: expected {address} to be answered by the process of {}, got the \
             identity {answering:?}",
            row.answered_by
        );
    }
}

/// Both environments report a health colour and a status a RUNNING environment
/// reports, and the address each is served at is the one it published before the
/// swap.
async fn assert_still_running(
    emulator: &Emulator,
    phase: &str,
    addresses: &[((&str, Member), String)],
) {
    for environment in [BLUE, GREEN] {
        let case = format!("{phase}: {environment} is still running");
        let described = described(emulator, &case, environment).await;
        let health = described.expect("Environments/member/Health", &case);
        assert_eq!(
            health,
            eb::state::HEALTH_GREEN,
            "case {case:?}: a swap of the names must leave the health where it was, got \
             {health:?}"
        );
        let status = described.expect("Environments/member/Status", &case);
        assert!(
            RUNNING_STATUSES.contains(&status),
            "case {case:?}: expected a status in {RUNNING_STATUSES:?}, got {status:?}"
        );
        let own = described.expect("Environments/member/EndpointURL", &case);
        let before = addresses
            .iter()
            .find(|((of, member), _)| *of == environment && *member == Member::Endpoint)
            .map(|(_, address)| address.as_str())
            .unwrap_or_default();
        assert_eq!(
            own, before,
            "case {case:?}: a swap of the names must leave the environment's own address alone"
        );
    }
}

/// RULE: a published `CNAME` is served by the environment carrying that name now,
/// so `SwapEnvironmentCNAMEs` exchanges which environment's running application
/// process answers at each of the two names — while each environment's own
/// `EndpointURL` keeps reaching its own, unreplaced process, and both environments
/// go on reporting a running environment's health and status.
#[tokio::test]
async fn swapping_the_names_exchanges_which_process_answers_at_them() {
    let case = "a blue/green cut-over";
    let emulator = Emulator::with_object_storage();
    published(&emulator, case, "v-swap-blue", &[]).await;
    published(&emulator, case, "v-swap-green", &[]).await;
    launched(&emulator, case, BLUE, "v-swap-blue", &[]).await;
    launched(&emulator, case, GREEN, "v-swap-green", &[]).await;

    // The four values the API published, which is all the dials know.
    let mut addresses: Vec<((&str, Member), String)> = Vec::new();
    for environment in [BLUE, GREEN] {
        for member in [Member::Cname, Member::Endpoint] {
            let address = published_address(&emulator, case, environment, member).await;
            addresses.push(((environment, member), address));
        }
    }
    for ((of, member), address) in &addresses {
        assert_eq!(
            addresses
                .iter()
                .filter(|(_, beside)| beside == address)
                .count(),
            1,
            "case {case:?}: every published address names one thing, but the {} of {of} is \
             {address:?}",
            member.member()
        );
    }

    // Each environment's own address identifies its own process, which is what the
    // rows below are asserted against. Two environments run two processes, so the
    // two identities differ.
    let mut booted: Vec<(&str, String)> = Vec::new();
    for environment in [BLUE, GREEN] {
        let address = addresses
            .iter()
            .find(|((of, member), _)| *of == environment && *member == Member::Endpoint)
            .map(|(_, address)| address.clone())
            .expect("the own address read above");
        booted.push((environment, boot_at(&emulator, case, &address).await));
    }
    assert_ne!(
        booted[0].1, booted[1].1,
        "case {case:?}: the two environments must run processes of their own, got {booted:?}"
    );

    assert_rows(&emulator, "before the swap", BEFORE_ROWS, &addresses, &booted).await;
    assert_still_running(&emulator, "before the swap", &addresses).await;

    // Selected by name on the way over …
    ok(
        &emulator,
        case,
        "SwapEnvironmentCNAMEs",
        &[
            ("SourceEnvironmentName", BLUE),
            ("DestinationEnvironmentName", GREEN),
        ],
    )
    .await;

    // The control plane reports the names exactly exchanged …
    for (environment, other) in [(BLUE, GREEN), (GREEN, BLUE)] {
        let now_held = published_address(&emulator, case, environment, Member::Cname).await;
        let was_the_others = addresses
            .iter()
            .find(|((of, member), _)| *of == other && *member == Member::Cname)
            .map(|(_, address)| address.as_str())
            .unwrap_or_default();
        assert_eq!(
            now_held, was_the_others,
            "case {case:?}: the swap must give {environment} the name {other} published"
        );
    }
    // … and the traffic follows: the addresses dialled are the SAME strings as
    // before, and the identities answering at them are the SAME processes — only
    // which of them answers where has changed.
    assert_rows(&emulator, "after the swap", SWAPPED_ROWS, &addresses, &booted).await;
    assert_still_running(&emulator, "after the swap", &addresses).await;

    // … and by id on the way back: the same exchange, selected the other way the
    // model allows, which rolls the cut-over back.
    let blue_id = reported(&emulator, case, BLUE, "EnvironmentId").await;
    let green_id = reported(&emulator, case, GREEN, "EnvironmentId").await;
    ok(
        &emulator,
        case,
        "SwapEnvironmentCNAMEs",
        &[
            ("SourceEnvironmentId", blue_id.as_str()),
            ("DestinationEnvironmentId", green_id.as_str()),
        ],
    )
    .await;
    assert_rows(
        &emulator,
        "after swapping back",
        BEFORE_ROWS,
        &addresses,
        &booted,
    )
    .await;
    assert_still_running(&emulator, "after swapping back", &addresses).await;
}
