// SPDX-License-Identifier: CC0-1.0

//! The WORDING of the refusals `StartPracticeRun` answers on its own, driven end to end
//! over the wire.
//!
//! RULE: each zonal-shift operation words a refusal class AS THAT OPERATION states it, so
//! `StartPracticeRun` answers an `awayFrom` the resource is not managed for with its own
//! fixed sentence — not the one a customer-initiated traffic shift answers for the same
//! class — and a day the configuration blocks with its own fixed sentence; both carry the
//! `reason` the model marks `@required` (`UnsupportedAz`, `PracticeInBlockedDates`) and
//! nothing of the request or of the store: no zone, no resource identifier, no date, no
//! comment.
//!
//! The rows span what the rule generalises over: WHICH resource (each resource the store
//! seeds, of differing zone counts, plus one another service registered in another Region),
//! WHICH form the rejected zone takes (a zone of the resource's own Region it is not
//! deployed in, a zone of another Region, one of its own zones in another case, a value
//! that names no zone at all, and one at `AvailabilityZone`'s `@length` maximum of 20 —
//! `smithy_query(query="shape", shape="AvailabilityZone")`), the comment the caller sent,
//! and — for the calendar — WHERE in the blocked-date list the day of the call sits.
//!
//! The sentences are written out as literals here rather than read off the constants the
//! handler builds its refusals from, so what is pinned is the TEXT a client sees and not
//! merely that the handler and the test agree. The same call through `StartZonalShift` is
//! asserted beside the practice-run one, because the two sentences being DIFFERENT is half
//! of the rule, and a row whose `awayFrom` IS one of the resource's zones is served, so the
//! refusal follows from the precondition rather than from the wording.

use serde_json::{json, Value};

use service_com_amazonaws_arczonalshift_percdataplane::ops::types::{
    VALIDATION_EXCEPTION_REASON_VALUES, ZONAL_SHIFT_STATUS_VALUES,
};

use super::practice_run_configuration::get_managed_resource;
use super::practice_run_start::{date_in, given_configuration, start_practice_run};
use super::registered_managed_resources::register;
use super::shift_refusal_sentences::states_nothing_of;
use super::zonal_shift_lifecycle::{call, emulator, error_code, seeded, start_body};

/// The sentence ARC states when `awayFrom` names an Availability Zone the resource is not
/// managed for and a PRACTICE RUN is what was asked for. Fixed text in full, trailing
/// period included.
const PRACTICE_RUN_UNSUPPORTED_AZ: &str = "Cannot start a zonal shift away from the \
     requested availability zone because the resource is not managed for it.";

/// The sentence ARC states for the same class when a customer-initiated TRAFFIC SHIFT is
/// what was asked for: the other half of the rule, and not the practice run's.
const TRAFFIC_SHIFT_UNSUPPORTED_AZ: &str = "Invalid availability zone.";

/// The sentence ARC states when the day the call falls on is one of the resource's blocked
/// dates. Fixed text in full, with no trailing period.
const IN_BLOCKED_DATES: &str = "Cannot start practice run during blocked dates";

/// A refused call's status, error class, `reason` and `message`, each named in the failure.
fn refusal(
    case: &str,
    status: u16,
    body: &Value,
    expected_status: u16,
    expected_code: &str,
    expected_reason: &str,
    expected_message: &str,
) {
    assert_eq!(
        status, expected_status,
        "case {case:?}: expected HTTP {expected_status}, got {status} {body}"
    );
    assert_eq!(
        (
            error_code(body).as_str(),
            body["reason"].as_str(),
            body["message"].as_str(),
        ),
        (
            expected_code,
            Some(expected_reason),
            Some(expected_message)
        ),
        "case {case:?}: expected {expected_code} / {expected_reason} / {expected_message:?}, \
         got {body}"
    );
}

/// Assert the resource holds no zonal shift at all, so the refusal is all that came of the
/// call.
async fn holds_no_shift(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    resource: &str,
) {
    let (status, read_back) = get_managed_resource(router, resource).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the resource reads back, got {status} {read_back}"
    );
    let shifts: Vec<&Value> = read_back["zonalShifts"]
        .as_array()
        .map(|shifts| shifts.iter().collect())
        .unwrap_or_default();
    assert!(
        shifts.is_empty(),
        "case {case:?}: a refused start leaves the resource with no shift, got {read_back}"
    );
}

/// RULE (above) for the unsupported zone, over every seeded resource and one registered in
/// another Region, crossed with the forms a rejected `awayFrom` takes.
#[tokio::test]
async fn an_away_from_the_resource_is_not_managed_for_states_the_practice_runs_own_sentence() {
    let (router, engine) = emulator();
    let mut resources = seeded(&engine);
    // A resource another service registered, in another Region and with zones of its own,
    // so the sentence cannot be coming from the seeded set.
    let registered = "arn:aws:elasticloadbalancing:eu-west-1:000000000000:loadbalancer/net/\
                      unmanaged-zone-probe/0123456789abcdef";
    register(
        &engine,
        registered,
        "unmanaged-zone-probe",
        &["euw1-az1", "euw1-az2", "euw1-az3"],
    );
    resources.push((
        registered.to_string(),
        vec![
            "euw1-az1".to_string(),
            "euw1-az2".to_string(),
            "euw1-az3".to_string(),
        ],
    ));

    for (resource, zones) in &resources {
        given_configuration(&router, resource, &[]).await;
        // A zone of the resource's OWN Region that it is not deployed in, derived from the
        // prefix its own zones carry rather than written out, so every resource gets one.
        let (prefix, _) = zones[0]
            .rsplit_once("-az")
            .expect("an Availability Zone ID is <region code>-az<n>");
        let same_region = (1..=6)
            .map(|index| format!("{prefix}-az{index}"))
            .find(|zone| !zones.contains(zone))
            .expect("a managed resource spans fewer than six zones");
        let rows: Vec<(String, String)> = vec![
            (
                "a zone of the resource's Region it is not deployed in".to_string(),
                same_region,
            ),
            (
                "a zone of another Region".to_string(),
                "apne1-az4".to_string(),
            ),
            (
                "its own zone in upper case".to_string(),
                zones[0].to_uppercase(),
            ),
            (
                "a value that names no zone at all".to_string(),
                "nope".to_string(),
            ),
            (
                "a value at the modelled length maximum".to_string(),
                "z".repeat(20),
            ),
        ];
        for (form, away_from) in rows {
            let case = format!("{form} ({away_from}) for {resource}");
            let comment = format!("practice run away from {away_from}");
            let (status, refused) =
                start_practice_run(&router, resource, &away_from, &comment).await;
            refusal(
                &case,
                status,
                &refused,
                400,
                "ValidationException",
                "UnsupportedAz",
                PRACTICE_RUN_UNSUPPORTED_AZ,
            );
            assert!(
                VALIDATION_EXCEPTION_REASON_VALUES.contains(&"UnsupportedAz"),
                "case {case:?}: UnsupportedAz is not a ValidationExceptionReason the model \
                 declares"
            );
            let message = refused["message"].as_str().unwrap_or_default();
            let mut withheld: Vec<&str> = vec![away_from.as_str(), resource.as_str(), &comment];
            withheld.extend(zones.iter().map(String::as_str));
            states_nothing_of(&case, message, &withheld);
            holds_no_shift(&case, &router, resource).await;

            // The same class reached through the operation that starts a customer-initiated
            // traffic shift states the OTHER sentence, so neither operation is answering
            // with the other's wording.
            let (status, shift_refused) = call(
                &router,
                "POST",
                "/zonalshifts",
                &start_body(resource, &away_from, "1h", &comment),
            )
            .await;
            refusal(
                &format!("{case} through StartZonalShift"),
                status,
                &shift_refused,
                400,
                "ValidationException",
                "UnsupportedAz",
                TRAFFIC_SHIFT_UNSUPPORTED_AZ,
            );
        }

        // The control: a zone the resource IS managed for is served, so the refusals above
        // follow from the precondition and not from the operation.
        let case = format!("{resource} away from {}", zones[0]);
        let (status, started) =
            start_practice_run(&router, resource, &zones[0], "away from a managed zone").await;
        assert_eq!(
            status, 200,
            "case {case:?}: a zone the resource is managed for is served, got {status} {started}"
        );
        assert_eq!(
            started["status"].as_str(),
            Some("ACTIVE"),
            "case {case:?}: a started practice run is ACTIVE, got {started}"
        );
        assert!(
            ZONAL_SHIFT_STATUS_VALUES.contains(&"ACTIVE"),
            "case {case:?}: ACTIVE is not a ZonalShiftStatus the model declares"
        );
    }
}

/// RULE (above) for the calendar half: a day the configuration blocks is refused 409 with
/// ARC's own sentence for that blocker, wherever in the blocked-date list the day of the
/// call sits.
#[tokio::test]
async fn a_blocked_date_states_arcs_own_sentence_wherever_it_sits_in_the_list() {
    // Rows differ along WHERE today sits among the dates the configuration holds — alone,
    // first, last, and between earlier and later days — none of which reaches the sentence.
    let rows: Vec<(&str, Value)> = vec![
        ("today alone", json!([date_in(0)])),
        ("today before later days", json!([date_in(0), date_in(3)])),
        ("today after earlier days", json!([date_in(-4), date_in(0)])),
        (
            "today between earlier and later days",
            json!([date_in(-9), date_in(-1), date_in(0), date_in(2), date_in(30)]),
        ),
    ];
    for (index, (case, blocked_dates)) in rows.iter().enumerate() {
        let (router, engine) = emulator();
        let name = format!("blocked-date-wording-{index}");
        let resource = format!(
            "arn:aws:elasticloadbalancing:us-west-2:000000000000:loadbalancer/net/{name}/\
             0123456789abcdef"
        );
        let zones = ["usw2-az2", "usw2-az1"];
        register(&engine, &resource, &name, &zones);
        given_configuration(
            &router,
            &resource,
            &[("blockedDates", blocked_dates.clone())],
        )
        .await;

        let comment = format!("run on a blocked date, {case}");
        let (status, refused) = start_practice_run(&router, &resource, zones[0], &comment).await;
        refusal(
            case,
            status,
            &refused,
            409,
            "ConflictException",
            "PracticeInBlockedDates",
            IN_BLOCKED_DATES,
        );
        let message = refused["message"].as_str().unwrap_or_default();
        let dates: Vec<String> = blocked_dates
            .as_array()
            .expect("the row's blocked dates are a list")
            .iter()
            .map(|date| date.as_str().unwrap_or_default().to_string())
            .collect();
        let mut withheld: Vec<&str> = vec![resource.as_str(), name.as_str(), zones[0], &comment];
        withheld.extend(dates.iter().map(String::as_str));
        states_nothing_of(case, message, &withheld);
        holds_no_shift(case, &router, &resource).await;
    }
}
