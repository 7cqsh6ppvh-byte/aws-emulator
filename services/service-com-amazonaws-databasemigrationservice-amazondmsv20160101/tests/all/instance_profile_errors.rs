// SPDX-License-Identifier: CC0-1.0

//! The two refusals the DMS instance-profile surface answers, and the wire form of the
//! instant a profile reports — end to end over the real request path (`POST /` with
//! `X-Amz-Target: AmazonDMSv20160101.<Op>` and an awsJson1_1 body), so the protocol codec
//! takes part exactly as it does for an SDK client.
//!
//! Three rules, each asserted over a set of inputs rather than over one recorded request:
//!
//! 1. A `CreateInstanceProfile` whose `InstanceProfileName` another instance profile of the
//!    account already holds is refused as a parameter VALUE the service will not accept —
//!    HTTP 400 `InvalidParameterValueException` — carrying AWS's sentence for that verdict,
//!    which states nothing about the profile that already holds the name. A create that
//!    names no profile cannot collide, since the name is what collides.
//! 2. A `DescribeInstanceProfiles` whose `Filters` narrow the answer to no instance profile
//!    is refused with HTTP 400 `ResourceNotFoundFault` and AWS's fixed sentence, which quotes
//!    back neither the filter names nor the values the request carried. An UNFILTERED
//!    describe is narrowed by nothing, so it still reports what the account holds — which may
//!    legitimately be nothing — and a filter one of whose values IS held still answers 200
//!    with the profiles it selects.
//! 3. `InstanceProfileCreationTime` resolves to the model's `date-time` timestamp shape, so
//!    it travels as an RFC 3339 / ISO 8601 STRING rather than as the `awsJson1_1`
//!    epoch-seconds number — on the create path and on the describe path alike, because the
//!    form belongs to the MEMBER.
//! 4. A `DeleteInstanceProfile` takes the profile out of the account, so a filtered describe
//!    stops reporting it and answers rule 2's refusal instead, and the name it held is free
//!    for the next create. The identifier it resolves is the same "name or ARN" handle rule 2
//!    filters on; one that names no profile is refused as a resource DMS could not find, and
//!    a profile a migration project still runs in is refused as a state it cannot be used
//!    from ("All migration projects associated with the instance profile must be deleted or
//!    modified before you can delete the instance profile").
//!
//! The lifecycle of a profile — what a create persists, what a describe reports, which
//! profiles the documented filter name selects, how the scan pages — is
//! `tests/all/instance_profiles.rs`; the model-wide reading of rule 3 is
//! `tests/all/data_provider_wire_form.rs`.

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};

use crate::migration_task_slice::{error_code, text, Emulator, ACCOUNT, REGION};

/// The error code DMS answers a parameter whose value it will not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The fixed sentence `CreateInstanceProfile` answers an `InstanceProfileName` another
/// instance profile of the account already holds with. It interpolates nothing: neither the
/// name the request carried nor anything about the profile that holds it.
const NAME_IN_USE: &str =
    "An instance profile with the provided name already exists. Enter a different name.";

/// The error code and the fixed message `DescribeInstanceProfiles` answers `Filters` that
/// select no instance profile with.
const NO_PROFILE_MATCHES: (&str, &str) = (
    "ResourceNotFoundFault",
    "DMS can't find Instance Profiles that match the provided filters. Change the filter \
     values, and try again.",
);

/// The error code and the fixed message `DeleteInstanceProfile` answers an
/// `InstanceProfileIdentifier` that names no instance profile the account holds with. It
/// names the resource KIND and not the identifier the request carried.
const NOT_FOUND: (&str, &str) = (
    "ResourceNotFoundFault",
    "DMS can't find the instance profile. Check that it exists in your AWS Region or choose \
     another instance profile.",
);

/// The one filter name the `Filters` member doc publishes: "The following filter names are
/// supported: instance-profile-identifier – The instance profile name or ARN."
/// (`smithy_query(query="doc",shape="DescribeInstanceProfilesMessage",member="Filters",model_path="services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json")`).
const IDENTIFIER_FILTER: &str = "instance-profile-identifier";

/// The profiles a describe reported, in the order it reported them.
fn profiles(response: &Value) -> Vec<Value> {
    response
        .pointer("/InstanceProfiles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// One filter on the one documented name, carrying `values`.
fn by_identifier(values: &[&str]) -> Value {
    json!([{ "Name": IDENTIFIER_FILTER, "Values": values }])
}

/// Create a profile, asserting a 200, and answer the profile the create reports.
async fn create(emulator: &Emulator, case: &str, body: &Value) -> Value {
    emulator
        .ok(case, "CreateInstanceProfile", body)
        .await
        .pointer("/InstanceProfile")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Assert that a describe narrowed by `filters` is refused as an instance profile DMS could
/// not find, with the fixed sentence and nothing of the request in it.
async fn assert_not_found(emulator: &Emulator, case: &str, filters: Value) {
    let (status, response) = emulator
        .call("DescribeInstanceProfiles", &json!({ "Filters": filters }))
        .await;
    assert_eq!(
        (status, error_code(&response), text(&response, "/message")),
        (
            400,
            NO_PROFILE_MATCHES.0.to_string(),
            NO_PROFILE_MATCHES.1.to_string()
        ),
        "case {case:?}: expected 400 {} {:?}, got {status} {response}",
        NO_PROFILE_MATCHES.0,
        NO_PROFILE_MATCHES.1
    );
    assert!(
        profiles(&response).is_empty(),
        "case {case:?}: expected a refusal carrying no listing, got {response}"
    );
}

/// The instant `value` names, asserted to be the RFC 3339 date-time STRING the model's
/// `date-time` format is.
fn assert_date_time_string(case: &str, value: &Value) -> DateTime {
    let rendered = value
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a date-time string, got {value}"));
    assert!(
        rendered.contains('T') && rendered.ends_with('Z'),
        "case {case:?}: expected an RFC 3339 instant in UTC, got {rendered:?}"
    );
    DateTime::from_str(rendered, Format::DateTime).unwrap_or_else(|error| {
        panic!("case {case:?}: {rendered:?} is no RFC 3339 date-time: {error}")
    })
}

#[tokio::test]
async fn a_name_another_instance_profile_holds_is_refused_as_an_invalid_parameter_value() {
    let emulator = Emulator::new();

    // The rows span what a name generalises over inside the grammar the model publishes for
    // the identifier a later operation names a profile by: its length, its case, and whether
    // it carries digits or hyphens.
    for (case, name) in [
        ("the narrowest name the grammar allows", "i"),
        ("a hyphenated name", "ip-sales-primary"),
        ("a name carrying digits", "ip2026"),
        ("a name in mixed case", "IpMixedCase"),
        (
            "a long name",
            "ip-a-rather-long-instance-profile-name-for-one-account",
        ),
    ] {
        let created = create(
            &emulator,
            case,
            &json!({ "InstanceProfileName": name, "NetworkType": "IPV4" }),
        )
        .await;
        let arn = text(&created, "/InstanceProfileArn");

        // The SECOND create with that name, carrying different members, so the refusal is
        // the name's and not any other member's.
        let (status, response) = emulator
            .call(
                "CreateInstanceProfile",
                &json!({
                    "InstanceProfileName": name,
                    "NetworkType": "DUAL",
                    "Description": "a second profile asking for a name already held",
                    "PubliclyAccessible": false,
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                INVALID_PARAMETER_VALUE.to_string(),
                NAME_IN_USE.to_string()
            ),
            "case {case:?}: expected the create to be refused as an invalid parameter value, \
             got {status} {response}"
        );
        // The sentence is fixed — the equality above is over one constant for every row, so
        // nothing of the request is interpolated into it — and in particular it leaks no
        // handle of the profile that holds the name.
        let message = text(&response, "/message");
        assert!(
            !message.contains(&arn),
            "case {case:?}: expected the refusal to leak no internal handle, got {message:?}"
        );
        // And the refused create persisted nothing: the name still names the FIRST profile.
        let described = emulator
            .ok(
                case,
                "DescribeInstanceProfiles",
                &json!({ "Filters": by_identifier(&[name]) }),
            )
            .await;
        assert_eq!(
            profiles(&described),
            vec![created.clone()],
            "case {case:?}: expected the name to still select the first profile, got {described}"
        );
    }

    // A name is what collides, so a create that names NO profile cannot collide with one:
    // two unnamed profiles are both accepted.
    for case in ["the first unnamed profile", "a second unnamed profile"] {
        create(&emulator, case, &json!({})).await;
    }
}

#[tokio::test]
async fn filters_that_select_no_instance_profile_are_refused_as_not_found() {
    let emulator = Emulator::new();

    // An EMPTY account answers an unfiltered describe with what it holds — nothing.
    let empty = emulator
        .ok(
            "an unfiltered describe of an empty account",
            "DescribeInstanceProfiles",
            &json!({}),
        )
        .await;
    assert_eq!(
        profiles(&empty),
        Vec::<Value>::new(),
        "case \"an unfiltered describe of an empty account\": expected an empty list, got {empty}"
    );

    // A filter selects nothing whether or not the account holds profiles: the narrowing is
    // what the refusal is about.
    assert_not_found(
        &emulator,
        "a name nobody holds, on an empty account",
        by_identifier(&["ip-nobody-holds"]),
    )
    .await;

    let held = create(
        &emulator,
        "a profile to narrow away from",
        &json!({ "InstanceProfileName": "ip-held" }),
    )
    .await;
    let held_arn = text(&held, "/InstanceProfileArn");
    let other = create(
        &emulator,
        "a second profile beside it",
        &json!({ "InstanceProfileName": "ip-beside" }),
    )
    .await;

    // An ARN of this service that names no profile, built the way this emulator mints one.
    let absent_arn =
        format!("arn:aws:dms:{REGION}:{ACCOUNT}:instance-profile:ABSENTABSENTABSENTABSENTABSE");

    for (case, filters) in [
        ("a name nobody holds", by_identifier(&["ip-nobody-holds"])),
        ("an ARN nobody holds", by_identifier(&[absent_arn.as_str()])),
        (
            "several values, none of them held",
            by_identifier(&["ip-nobody-holds", "ip-nobody-else-holds", &absent_arn]),
        ),
        (
            "a held name under another filter that selects nothing",
            json!([
                { "Name": IDENTIFIER_FILTER, "Values": ["ip-held"] },
                { "Name": IDENTIFIER_FILTER, "Values": ["ip-nobody-holds"] },
            ]),
        ),
        (
            "two filters whose selections do not meet",
            json!([
                { "Name": IDENTIFIER_FILTER, "Values": ["ip-held"] },
                { "Name": IDENTIFIER_FILTER, "Values": ["ip-beside"] },
            ]),
        ),
        (
            "a held ARN narrowed away by the other profile's name",
            json!([
                { "Name": IDENTIFIER_FILTER, "Values": [held_arn.as_str()] },
                { "Name": IDENTIFIER_FILTER, "Values": ["ip-beside"] },
            ]),
        ),
    ] {
        assert_not_found(&emulator, case, filters).await;
    }

    // One value that IS held selects that profile, whatever else the filter names: the
    // refusal is only for a filter that selects NOTHING. The rows span the two handles a
    // profile answers to and a filter carrying more values than it selects.
    for (case, filters, expected) in [
        (
            "the profile by name",
            by_identifier(&["ip-held"]),
            vec![held.clone()],
        ),
        (
            "the profile by ARN",
            by_identifier(&[held_arn.as_str()]),
            vec![held.clone()],
        ),
        (
            "one held value beside one nobody holds",
            by_identifier(&["ip-nobody-holds", "ip-held"]),
            vec![held.clone()],
        ),
        (
            "both profiles, by the two names one filter carries",
            by_identifier(&["ip-beside", "ip-held"]),
            vec![held.clone(), other.clone()],
        ),
    ] {
        let described = emulator
            .ok(
                case,
                "DescribeInstanceProfiles",
                &json!({ "Filters": filters }),
            )
            .await;
        assert_eq!(
            profiles(&described),
            expected,
            "case {case:?}: expected the filter to select {} profile(s), got {described}",
            expected.len()
        );
    }

    // And an unfiltered describe of an account that holds profiles still answers with them.
    let all = emulator
        .ok(
            "an unfiltered describe",
            "DescribeInstanceProfiles",
            &json!({}),
        )
        .await;
    assert_eq!(
        profiles(&all),
        vec![held, other],
        "case \"an unfiltered describe\": expected every profile the account holds, got {all}"
    );
}

#[tokio::test]
async fn the_creation_time_is_a_date_time_string_on_every_path_that_reports_it() {
    let emulator = Emulator::new();

    // The rows differ in what else the create carried, so the form is asserted about the
    // MEMBER rather than about one request's shape.
    for (case, body) in [
        ("a profile created from nothing but defaults", json!({})),
        (
            "a profile the request named",
            json!({ "InstanceProfileName": "ip-when-created" }),
        ),
        (
            "a profile carrying every member a create takes without another resource",
            json!({
                "InstanceProfileName": "ip-when-created-fully",
                "Description": "the profile a wire-form row creates",
                "NetworkType": "IPV6",
                "PubliclyAccessible": false,
                "VpcSecurityGroups": ["sg-0a1b2c3d"],
                "Tags": [{ "Key": "team", "Value": "migrations" }],
            }),
        ),
    ] {
        let created = create(&emulator, case, &body).await;
        let at = assert_date_time_string(case, &created["InstanceProfileCreationTime"]);
        assert!(
            at.secs() > 0,
            "case {case:?}: expected the instant the profile was created, got {created}"
        );

        // The form belongs to the member, so every reader reports the same text.
        let arn = text(&created, "/InstanceProfileArn");
        let described = emulator
            .ok(
                case,
                "DescribeInstanceProfiles",
                &json!({ "Filters": by_identifier(&[arn.as_str()]) }),
            )
            .await;
        let reported = profiles(&described);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected the ARN to select exactly one profile, got {described}"
        );
        assert_date_time_string(case, &reported[0]["InstanceProfileCreationTime"]);
        assert_eq!(
            reported[0]["InstanceProfileCreationTime"], created["InstanceProfileCreationTime"],
            "case {case:?}: expected the describe to report the create's own creation time, got \
             {:?} then {:?}",
            created["InstanceProfileCreationTime"], reported[0]["InstanceProfileCreationTime"]
        );
    }
}

#[tokio::test]
async fn a_deleted_instance_profile_is_the_profiles_last_appearance() {
    let emulator = Emulator::new();

    // The rows span the two handles "the instance profile name or ARN" resolves, so the
    // delete is asserted about the identifier rather than about one spelling of it.
    for (case, by_arn) in [("by name", false), ("by ARN", true)] {
        let name = format!("ip-deleted-{}", if by_arn { "arn" } else { "name" });
        let created = create(
            &emulator,
            case,
            &json!({ "InstanceProfileName": name, "NetworkType": "DUAL" }),
        )
        .await;
        let arn = text(&created, "/InstanceProfileArn");
        let identifier = if by_arn { arn.clone() } else { name.clone() };

        let deleted = emulator
            .ok(
                case,
                "DeleteInstanceProfile",
                &json!({ "InstanceProfileIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            deleted.pointer("/InstanceProfile"),
            Some(&created),
            "case {case:?}: expected the delete to answer the profile that was deleted, got \
             {deleted}"
        );

        // The profile is gone from the account, so the filter that selected it now selects
        // nothing — which is rule 2's refusal, over either handle.
        for (handle, value) in [("its name", name.as_str()), ("its ARN", arn.as_str())] {
            assert_not_found(
                &emulator,
                &format!("{case}, then a describe by {handle}"),
                by_identifier(&[value]),
            )
            .await;
        }

        // A second delete of the same identifier names no profile the account holds.
        let (status, response) = emulator
            .call(
                "DeleteInstanceProfile",
                &json!({ "InstanceProfileIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (400, NOT_FOUND.0.to_string(), NOT_FOUND.1.to_string()),
            "case {case:?}: expected a second delete to be refused as not found, got {status} \
             {response}"
        );

        // And the name it held is free again: the create that was refused while the profile
        // existed is accepted once it is gone.
        let recreated = create(
            &emulator,
            &format!("{case}, then the name again"),
            &json!({ "InstanceProfileName": name }),
        )
        .await;
        assert_ne!(
            text(&recreated, "/InstanceProfileArn"),
            arn,
            "case {case:?}: expected the second profile to be minted its own ARN"
        );
    }
}

#[tokio::test]
async fn a_delete_is_refused_for_an_identifier_it_cannot_resolve_or_a_profile_in_use() {
    let emulator = Emulator::new();

    let held = create(
        &emulator,
        "a profile a migration project runs in",
        &json!({ "InstanceProfileName": "ip-in-use" }),
    )
    .await;
    let held_arn = text(&held, "/InstanceProfileArn");

    // An identifier the account resolves to no profile, whichever handle it is written as.
    let absent_arn =
        format!("arn:aws:dms:{REGION}:{ACCOUNT}:instance-profile:ABSENTABSENTABSENTABSENTABSE");
    for (case, identifier) in [
        ("a name nobody holds", "ip-nobody-holds"),
        ("an ARN nobody holds", absent_arn.as_str()),
        ("a name differing only in case", "IP-IN-USE"),
    ] {
        let (status, response) = emulator
            .call(
                "DeleteInstanceProfile",
                &json!({ "InstanceProfileIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (400, NOT_FOUND.0.to_string(), NOT_FOUND.1.to_string()),
            "case {case:?}: expected the delete to be refused as not found, got {status} \
             {response}"
        );
    }

    // "All migration projects associated with the instance profile must be deleted or
    // modified before you can delete the instance profile": the project is built out of
    // resources each created through its own operation, so the profile is held because a
    // project really names it.
    for side in ["source", "target"] {
        emulator
            .ok(
                "the project's data providers",
                "CreateDataProvider",
                &json!({
                    "DataProviderName": format!("ip-in-use-{side}"),
                    "Engine": "postgres",
                    "Settings": {
                        "PostgreSqlSettings": {
                            "ServerName": format!("{side}.data.example.com"),
                            "Port": 5432,
                            "DatabaseName": "appdb",
                        },
                    },
                }),
            )
            .await;
    }
    emulator
        .ok(
            "the project that runs in the profile",
            "CreateMigrationProject",
            &json!({
                "MigrationProjectName": "mp-holding-ip",
                "InstanceProfileIdentifier": "ip-in-use",
                "SourceDataProviderDescriptors": [
                    { "DataProviderIdentifier": "ip-in-use-source" },
                ],
                "TargetDataProviderDescriptors": [
                    { "DataProviderIdentifier": "ip-in-use-target" },
                ],
            }),
        )
        .await;

    for (case, identifier) in [
        ("the held profile by name", "ip-in-use"),
        ("the held profile by ARN", held_arn.as_str()),
    ] {
        let (status, response) = emulator
            .call(
                "DeleteInstanceProfile",
                &json!({ "InstanceProfileIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                "InvalidResourceStateFault".to_string(),
                "All migration projects associated with the instance profile must be deleted \
                 or modified before you can delete the instance profile."
                    .to_string()
            ),
            "case {case:?}: expected the delete to be refused as an invalid resource state, \
             got {status} {response}"
        );
    }

    // A refused delete persisted nothing: the profile is still the one the create answered.
    let described = emulator
        .ok(
            "after the refusals",
            "DescribeInstanceProfiles",
            &json!({ "Filters": by_identifier(&["ip-in-use"]) }),
        )
        .await;
    assert_eq!(
        profiles(&described),
        vec![held],
        "case \"after the refusals\": expected the held profile to be unchanged, got {described}"
    );
}
