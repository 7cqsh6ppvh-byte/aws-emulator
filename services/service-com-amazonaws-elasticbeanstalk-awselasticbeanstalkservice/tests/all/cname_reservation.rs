// SPDX-License-Identifier: CC0-1.0

//! What a `SwapEnvironmentCNAMEs` leaves `CheckDNSAvailability` reporting, over
//! this service's awsQuery surface.
//!
//! RULE: a CNAME prefix is unavailable exactly while a live environment holds a
//! RESERVATION on the name it forms — the reservation its own `CNAMEPrefix` took
//! when it was created — and `CheckDNSAvailability` reports on those reservations
//! alone. A swap hands the two environments the addresses they ANSWER at and
//! transfers neither reservation, so it RELEASES both: after the exchange each of
//! the two prefixes answers `Available=true`, carrying the
//! `FullyQualifiedCNAME` it would reserve, even though each name still reaches
//! the environment the swap handed it to. A released reservation is not taken
//! back by swapping again, a prefix no swap touched stays reserved by the
//! environment that took it, and a reservation a live environment still holds
//! reserves nothing for this caller — the report carries no name for it.
//!
//! A launch is a different question from a reservation: two environments can
//! neither reserve nor ANSWER at one host name, so a create asking for a
//! released prefix is still refused while some live environment answers at that
//! name, and succeeds once nothing does.
//!
//! The rows span what the rule generalises over: which member the swap selects
//! each side by (id or name), which of the two prefixes is asked about, a prefix
//! no swap touched, and how many times the pair has been swapped.

use crate::lifecycle::{
    assert_published_cname, wait_for_status, Answer, Emulator, SOLUTION_STACK, TEST_REGION,
};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every case is created under.
const APPLICATION: &str = "cname-app";

/// How a swap names the pair of environments it exchanges.
#[derive(Debug, Clone, Copy)]
enum SelectBy {
    Id,
    Name,
}

/// One row: how the pair is selected, and the two environments it swaps.
struct Row {
    case: &'static str,
    select_by: SelectBy,
    source: &'static str,
    destination: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a pair selected by environment id",
            select_by: SelectBy::Id,
            source: "blue-by-id",
            destination: "green-by-id",
        },
        Row {
            case: "a pair selected by environment name",
            select_by: SelectBy::Name,
            source: "blue-by-name",
            destination: "green-by-name",
        },
    ]
}

/// The name a prefix would RESERVE in `TEST_REGION`, as
/// `CheckDNSAvailability$FullyQualifiedCNAME` reports it: the prefix, the Region
/// and this service's label in the zone this emulator announces its names in.
/// Spelled out here rather than read off the crate, so the FORM is what this
/// suite holds the report to; `fully_qualified_cname_form.rs` owns that form in
/// full.
fn reservable_name(prefix: &str) -> String {
    format!("{prefix}.{TEST_REGION}.{}", crate::lifecycle::CNAME_ZONE)
}

/// Create the environment `name` reserving the CNAME `prefix` forms, wait for the
/// provisioning that assigns it that name, and answer its `EnvironmentId` and the
/// `CNAME` it publishes — held to its form, since only the service can mint the
/// sub-domain that name carries.
async fn create(emulator: &Emulator, case: &str, name: &str, prefix: &str) -> (String, String) {
    let created = emulator
        .call(
            "CreateEnvironment",
            &[
                ("ApplicationName", APPLICATION),
                ("EnvironmentName", name),
                ("SolutionStackName", SOLUTION_STACK.as_str()),
                ("CNAMEPrefix", prefix),
            ],
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200 from CreateEnvironment, got {} and body {}",
        created.status, created.body
    );
    let environment_id = created.expect("EnvironmentId", case).to_string();
    // The launch RESERVED the name and is assigned it when the provisioning it
    // started finishes, so the published CNAME is read once the environment is
    // available.
    wait_for_status(emulator, case, name, eb::state::STATUS_READY).await;
    let cname = reported_cname(emulator, case, &environment_id).await;
    assert_published_cname(case, &cname, TEST_REGION, prefix);
    (environment_id, cname)
}

/// What `CheckDNSAvailability` answers for `prefix`.
async fn checked(emulator: &Emulator, case: &str, prefix: &str) -> Answer {
    let answer = emulator
        .call("CheckDNSAvailability", &[("CNAMEPrefix", prefix)])
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from CheckDNSAvailability, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// Assert that `prefix` reports UNAVAILABLE and that the report reserves no name
/// for this caller, which is the pair the rule states together.
async fn assert_reserved(emulator: &Emulator, case: &str, prefix: &str, why: &str) {
    let answer = checked(emulator, case, prefix).await;
    assert_eq!(
        answer.expect("Available", case),
        "false",
        "case {case:?}: {why} ({prefix}), got {}",
        answer.body
    );
    assert!(
        answer.value("FullyQualifiedCNAME").is_none(),
        "case {case:?}: a prefix that is not available reserves no name ({prefix}), got {}",
        answer.body
    );
}

/// Assert that `prefix` reports AVAILABLE and names the CNAME it would reserve,
/// which is the pair the rule states together.
async fn assert_released(emulator: &Emulator, case: &str, prefix: &str, why: &str) {
    let answer = checked(emulator, case, prefix).await;
    assert_eq!(
        answer.expect("Available", case),
        "true",
        "case {case:?}: {why} ({prefix}), got {}",
        answer.body
    );
    assert_eq!(
        answer.expect("FullyQualifiedCNAME", case),
        reservable_name(prefix),
        "case {case:?}: an available prefix names the CNAME it would reserve ({prefix}), got {}",
        answer.body
    );
}

/// The CNAME `DescribeEnvironments` reports for the environment `environment_id`.
async fn reported_cname(emulator: &Emulator, case: &str, environment_id: &str) -> String {
    let described = emulator
        .call(
            "DescribeEnvironments",
            &[("EnvironmentIds.member.1", environment_id)],
        )
        .await;
    described
        .expect("Environments/member/CNAME", case)
        .to_string()
}

/// Swap the pair of environments `row` names.
async fn swap(emulator: &Emulator, row: &Row, source_id: &str, destination_id: &str) {
    let params: Vec<(&str, &str)> = match row.select_by {
        SelectBy::Id => vec![
            ("SourceEnvironmentId", source_id),
            ("DestinationEnvironmentId", destination_id),
        ],
        SelectBy::Name => vec![
            ("SourceEnvironmentName", row.source),
            ("DestinationEnvironmentName", row.destination),
        ],
    };
    let swapped = emulator.call("SwapEnvironmentCNAMEs", &params).await;
    assert_eq!(
        swapped.status, 200,
        "case {:?}: expected 200 from SwapEnvironmentCNAMEs, got {} and body {}",
        row.case, swapped.status, swapped.body
    );
}

/// Create the application every row below works under.
async fn create_application(emulator: &Emulator, case: &str) {
    let created = emulator
        .call("CreateApplication", &[("ApplicationName", APPLICATION)])
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200 from CreateApplication, got {} and body {}",
        created.status, created.body
    );
}

#[tokio::test]
async fn a_swap_releases_both_exchanged_prefix_reservations() {
    let emulator = Emulator::new();
    create_application(&emulator, "setup").await;

    for row in rows() {
        let case = row.case;
        let source_prefix = format!("{}-prefix", row.source);
        let destination_prefix = format!("{}-prefix", row.destination);
        let (source_id, source_cname) = create(&emulator, case, row.source, &source_prefix).await;
        let (destination_id, destination_cname) =
            create(&emulator, case, row.destination, &destination_prefix).await;
        // An untouched prefix, so what the swap releases is asserted against a
        // reservation no swap moved.
        let untouched_prefix = format!("{}-untouched", row.source);
        let (untouched_id, untouched_cname) = create(
            &emulator,
            case,
            &format!("{}-untouched", row.source),
            &untouched_prefix,
        )
        .await;

        // Each environment reserves the name its own prefix formed, so none of
        // the three prefixes is available before the swap.
        for prefix in [&source_prefix, &destination_prefix, &untouched_prefix] {
            assert_reserved(
                &emulator,
                case,
                prefix,
                "a prefix the environment that took it still reserves must report unavailable",
            )
            .await;
        }

        swap(&emulator, &row, &source_id, &destination_id).await;

        // Each environment now answers at the OTHER's name...
        assert_eq!(
            reported_cname(&emulator, case, &source_id).await,
            destination_cname,
            "case {case:?}: the swap must hand the source the destination's CNAME"
        );
        assert_eq!(
            reported_cname(&emulator, case, &destination_id).await,
            source_cname,
            "case {case:?}: the swap must hand the destination the source's CNAME"
        );
        // ... and the exchange transferred neither reservation, so both are
        // released and each exchanged prefix is free to reserve again.
        for prefix in [&source_prefix, &destination_prefix] {
            assert_released(
                &emulator,
                case,
                prefix,
                "a swap releases the prefix's reservation, so it must report available",
            )
            .await;
        }
        // The prefix no swap touched is still reserved by the environment that
        // took it.
        assert_reserved(
            &emulator,
            case,
            &untouched_prefix,
            "a prefix no swap touched keeps its reservation",
        )
        .await;
        assert_eq!(
            reported_cname(&emulator, case, &untouched_id).await,
            untouched_cname,
            "case {case:?}: the untouched environment keeps its own CNAME"
        );

        // A launch is a different question: a name a live environment ANSWERS at
        // cannot be taken, because two environments cannot answer at one host
        // name. The refusal quotes the name the environment answering at that
        // prefix carries, which the swap handed it.
        let taken = emulator
            .call(
                "CreateEnvironment",
                &[
                    ("ApplicationName", APPLICATION),
                    ("EnvironmentName", &format!("{}-intruder", row.source)),
                    ("SolutionStackName", SOLUTION_STACK.as_str()),
                    ("CNAMEPrefix", source_prefix.as_str()),
                ],
            )
            .await;
        assert_eq!(
            taken.status, 400,
            "case {case:?}: expected the create to refuse a name an environment answers at, \
             got {} and body {}",
            taken.status, taken.body
        );
        let expected = format!("DNS name ({source_cname}) is not available.");
        assert_eq!(
            taken.error_message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            taken.error_message()
        );

        // Swapping back restores both addresses and takes no reservation back:
        // the swap transfers none, so both prefixes go on reporting available.
        swap(&emulator, &row, &source_id, &destination_id).await;
        assert_eq!(
            reported_cname(&emulator, case, &source_id).await,
            source_cname,
            "case {case:?}: swapping twice must restore the source's CNAME"
        );
        for prefix in [&source_prefix, &destination_prefix] {
            assert_released(
                &emulator,
                case,
                prefix,
                "a second swap transfers no reservation either, so the prefix stays available",
            )
            .await;
        }
    }
}

/// Checking a prefix a swap released neither takes it nor gives it away: a report
/// changes nothing a later caller sees.
#[tokio::test]
async fn checking_a_released_prefix_changes_nothing() {
    let emulator = Emulator::new();
    let case = "a released prefix read twice";
    create_application(&emulator, case).await;
    let (source_id, blue_cname) = create(&emulator, case, "blue", "blue-prefix").await;
    let (destination_id, green_cname) = create(&emulator, case, "green", "green-prefix").await;
    let swapped = emulator
        .call(
            "SwapEnvironmentCNAMEs",
            &[
                ("SourceEnvironmentId", source_id.as_str()),
                ("DestinationEnvironmentId", destination_id.as_str()),
            ],
        )
        .await;
    assert_eq!(
        swapped.status, 200,
        "case {case:?}: expected 200 from SwapEnvironmentCNAMEs, got {} and body {}",
        swapped.status, swapped.body
    );

    for round in 0..3 {
        assert_released(
            &emulator,
            case,
            "blue-prefix",
            &format!("round {round} must still report the released prefix available"),
        )
        .await;
    }
    // And the environments are exactly as the swap left them.
    assert_eq!(
        reported_cname(&emulator, case, &source_id).await,
        green_cname,
        "case {case:?}: the reads must not move either CNAME"
    );
    assert_eq!(
        reported_cname(&emulator, case, &destination_id).await,
        blue_cname,
        "case {case:?}: the reads must not move either CNAME"
    );
}

/// A prefix whose reservation a swap released is reservable again once no live
/// environment answers at the name either — the other half of the rule a launch
/// is held to.
#[tokio::test]
async fn a_released_prefix_is_reserved_again_by_the_next_launch_that_takes_it() {
    let emulator = Emulator::new();
    let case = "a released prefix relaunched";
    create_application(&emulator, case).await;
    let (source_id, _) = create(&emulator, case, "cut-over-old", "cut-over-old-prefix").await;
    let (destination_id, _) = create(&emulator, case, "cut-over-new", "cut-over-new-prefix").await;
    let swapped = emulator
        .call(
            "SwapEnvironmentCNAMEs",
            &[
                ("SourceEnvironmentId", source_id.as_str()),
                ("DestinationEnvironmentId", destination_id.as_str()),
            ],
        )
        .await;
    assert_eq!(
        swapped.status, 200,
        "case {case:?}: expected 200 from SwapEnvironmentCNAMEs, got {} and body {}",
        swapped.status, swapped.body
    );
    assert_released(
        &emulator,
        case,
        "cut-over-old-prefix",
        "the swap released the prefix the cut-over vacated",
    )
    .await;

    // The environment the swap handed that name to is terminated, so nothing
    // answers at the name either: the next launch may take it. Terminating is a
    // transition the CLOCK completes, so the test waits for the CONDITION.
    let terminated = emulator
        .call(
            "TerminateEnvironment",
            &[("EnvironmentId", destination_id.as_str())],
        )
        .await;
    assert_eq!(
        terminated.status, 200,
        "case {case:?}: expected 200 from TerminateEnvironment, got {} and body {}",
        terminated.status, terminated.body
    );
    wait_for_status(
        &emulator,
        case,
        "cut-over-new",
        eb::state::STATUS_TERMINATED,
    )
    .await;
    assert_released(
        &emulator,
        case,
        "cut-over-old-prefix",
        "a prefix nothing reserves stays available",
    )
    .await;

    let relaunched = emulator
        .call(
            "CreateEnvironment",
            &[
                ("ApplicationName", APPLICATION),
                ("EnvironmentName", "cut-over-recycled"),
                ("SolutionStackName", SOLUTION_STACK.as_str()),
                ("CNAMEPrefix", "cut-over-old-prefix"),
            ],
        )
        .await;
    assert_eq!(
        relaunched.status, 200,
        "case {case:?}: a launch must be able to reserve a released prefix nothing answers at, \
         got {} and body {}",
        relaunched.status, relaunched.body
    );
    // The launch RESERVED it, so the prefix reports unavailable again from this
    // call onwards.
    assert_reserved(
        &emulator,
        case,
        "cut-over-old-prefix",
        "the launch that took the released prefix reserves it again",
    )
    .await;
}
