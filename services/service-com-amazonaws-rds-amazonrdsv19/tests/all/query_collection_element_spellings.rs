// SPDX-License-Identifier: CC0-1.0

//! How the ELEMENTS of a collection member of an `awsQuery` request to this front door are
//! named.
//!
//! RULE: a collection member of such a request carries its elements as a run of indexed form
//! fields, and the segment between the member and the index names the ELEMENT. Amazon RDS
//! reads that element whether the request spells it the way the model names it (`@xmlName` on
//! the collection's member — `AvailabilityZones.AvailabilityZone.1`, `Tags.Tag.1.Key`) or the
//! Smithy DEFAULT way (`AvailabilityZones.member.1`, `Tags.member.1.Key`), so both spellings
//! name the same list and the operation reads the elements the request carried either way. A
//! member the request carries NO element for is still a collection with no elements, and the
//! operation's own constraint on it is what refuses the request.
//!
//! The rows below span what the rule generalises over: both spellings and the flattened form;
//! a list of STRINGS (`AvailabilityZones`) and a list of STRUCTURES (`Tags`, `Filters`); one
//! element and several; a list whose element the model RENAMES and one it leaves at the Smithy
//! default (`TagKeys`, whose member carries no `@xmlName`); a create, a read and two tag
//! operations, so the rule is not a property of one handler; and the empty case, which stays
//! refused.
//!
//! Source: `smithy_query(query="shape", shape="AvailabilityZones,TagList,KeyList,FilterList")`
//! for which of those lists the model renames the element of.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it, each request is a real awsQuery form POST, and every
//! assertion reads the XML the emulator answered with.

use crate::db_capacity_reservations::{create_in, read_reservation};
use crate::db_instances::{call, emulator, expect_error, expect_ok, text, texts, REGION};

/// The DB instance class and engine every create below reserves capacity for: the only subject
/// under test is how the request spells its collection elements.
const CLASS: &str = "db.m5.large";
const ENGINE: &str = "mysql";

/// One spelling of a collection's elements, as a request writes the segment between the member
/// and the index.
struct Spelling {
    case: &'static str,
    /// The key the request carries each Availability Zone under, given the index.
    zone_key: fn(usize) -> String,
    /// The key the request carries each tag's `Key`/`Value` under, given the index.
    tag_keys: fn(usize) -> (String, String),
}

/// Every spelling of a collection's elements this wire carries.
const SPELLINGS: &[Spelling] = &[
    Spelling {
        case: "the element name the model gives it",
        zone_key: |at| format!("AvailabilityZones.AvailabilityZone.{at}"),
        tag_keys: |at| (format!("Tags.Tag.{at}.Key"), format!("Tags.Tag.{at}.Value")),
    },
    Spelling {
        case: "the Smithy default element name",
        zone_key: |at| format!("AvailabilityZones.member.{at}"),
        tag_keys: |at| {
            (
                format!("Tags.member.{at}.Key"),
                format!("Tags.member.{at}.Value"),
            )
        },
    },
    Spelling {
        case: "the flattened form, which interposes no element name",
        zone_key: |at| format!("AvailabilityZones.{at}"),
        tag_keys: |at| (format!("Tags.{at}.Key"), format!("Tags.{at}.Value")),
    },
];

/// The zones and tags every row creates its reservation with: more than one of each, so the
/// indexing is read as well as the element name.
const ZONES: [&str; 2] = ["us-west-2a", "us-west-2b"];
const TAGS: [(&str, &str); 2] = [("owner", "platform"), ("tier", "gold")];

/// The create one row sends: the four members every reservation needs, with the zones and tags
/// spelled the way that row spells them.
fn create_members(spelling: &Spelling, name: &str) -> Vec<(String, String)> {
    let mut members = vec![
        ("DBCapacityReservationName".to_string(), name.to_string()),
        ("Engine".to_string(), ENGINE.to_string()),
        ("DBInstanceClass".to_string(), CLASS.to_string()),
        ("CapacityPerAvailabilityZone".to_string(), "1".to_string()),
    ];
    for (index, zone) in ZONES.iter().enumerate() {
        members.push(((spelling.zone_key)(index + 1), (*zone).to_string()));
    }
    for (index, (key, value)) in TAGS.iter().enumerate() {
        let (key_field, value_field) = (spelling.tag_keys)(index + 1);
        members.push((key_field, (*key).to_string()));
        members.push((value_field, (*value).to_string()));
    }
    members
}

/// The `(Key, Value)` pairs a body reports.
fn reported_tags(body: &str) -> Vec<(String, String)> {
    texts(body, "Key")
        .into_iter()
        .zip(texts(body, "Value"))
        .collect()
}

/// RULE: every spelling names the same elements — the create reserves capacity in the zones
/// the request carried and stores the tags it carried, and the report reads them back.
#[tokio::test]
async fn every_spelling_of_a_collection_element_names_the_same_elements() {
    let router = emulator();

    for (index, spelling) in SPELLINGS.iter().enumerate() {
        let case = spelling.case;
        let name = format!("emu-elements-{index}");
        let created = expect_ok(
            case,
            create_in(&router, REGION, &create_members(spelling, &name)).await,
        );
        assert_eq!(
            texts(&created, "AvailabilityZone"),
            ZONES.map(str::to_string).to_vec(),
            "case {case:?}: expected one reserved zone per element the request carried, got \
             {created}"
        );
        assert_eq!(
            reported_tags(&created),
            TAGS.iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected the tags the request carried, got {created}"
        );

        // ...and the STORE agrees: the collection members were persisted, not just echoed.
        let read = expect_ok(case, read_reservation(&router, REGION, &name).await);
        assert_eq!(
            texts(&read, "AvailabilityZone"),
            ZONES.map(str::to_string).to_vec(),
            "case {case:?}: expected the stored reservation to hold capacity in the zones the \
             request carried, got {read}"
        );
        assert_eq!(
            reported_tags(&read),
            TAGS.iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected the stored reservation to carry the request's tags, got \
             {read}"
        );
    }
}

/// RULE: the same reading serves a list of structures on a READ — the `Filters` of
/// `DescribeDBCapacityReservations` select by either spelling.
#[tokio::test]
async fn a_filter_list_is_read_under_either_spelling() {
    let router = emulator();
    let wanted = "emu-filtered-one";
    let other = "emu-filtered-two";
    for name in [wanted, other] {
        expect_ok(
            name,
            create_in(&router, REGION, &create_members(&SPELLINGS[0], name)).await,
        );
    }

    for (case, filter_name, filter_value) in [
        (
            "a filter named the modelled way",
            "Filters.Filter.1.Name",
            "Filters.Filter.1.Values.Value.1",
        ),
        (
            "a filter named the Smithy default way",
            "Filters.member.1.Name",
            "Filters.member.1.Values.Value.1",
        ),
    ] {
        let reported = expect_ok(
            case,
            call(
                &router,
                "DescribeDBCapacityReservations",
                &[
                    (filter_name, "db-capacity-reservation-name"),
                    (filter_value, wanted),
                ],
            )
            .await,
        );
        assert_eq!(
            texts(&reported, "DBCapacityReservationName"),
            vec![wanted.to_string()],
            "case {case:?}: expected the filter to select the one reservation it names, got \
             {reported}"
        );
    }
}

/// RULE: the tag operations read their own collections the same way — `Tags` under either
/// spelling, and `TagKeys`, whose element the model does NOT rename, under the Smithy default
/// name it keeps.
#[tokio::test]
async fn the_tag_operations_read_their_collections_under_either_spelling() {
    let router = emulator();
    // A DB parameter group is the resource the tags are written to: it is created from three
    // scalar members alone, so nothing about the create is under test here.
    let created = expect_ok(
        "the resource the tags are written to",
        call(
            &router,
            "CreateDBParameterGroup",
            &[
                ("DBParameterGroupName", "emu-tagged-group"),
                ("DBParameterGroupFamily", "mysql8.0"),
                ("Description", "a-tagged-group"),
            ],
        )
        .await,
    );
    let arn = text(&created, "DBParameterGroupArn");

    for (case, key_field, value_field, key, value) in [
        (
            "tags named the modelled way",
            "Tags.Tag.1.Key",
            "Tags.Tag.1.Value",
            "modelled",
            "one",
        ),
        (
            "tags named the Smithy default way",
            "Tags.member.1.Key",
            "Tags.member.1.Value",
            "default",
            "two",
        ),
    ] {
        expect_ok(
            case,
            call(
                &router,
                "AddTagsToResource",
                &[
                    ("ResourceName", arn.as_str()),
                    (key_field, key),
                    (value_field, value),
                ],
            )
            .await,
        );
        let listed = expect_ok(
            case,
            call(&router, "ListTagsForResource", &[("ResourceName", &arn)]).await,
        );
        assert!(
            reported_tags(&listed).contains(&(key.to_string(), value.to_string())),
            "case {case:?}: expected the tag the request carried to be readable, got {listed}"
        );

        // `TagKeys` is a list the model leaves at the Smithy default element name, so the
        // default name is the modelled one and the removal reads it as it stands.
        expect_ok(
            case,
            call(
                &router,
                "RemoveTagsFromResource",
                &[("ResourceName", arn.as_str()), ("TagKeys.member.1", key)],
            )
            .await,
        );
        let after = expect_ok(
            case,
            call(&router, "ListTagsForResource", &[("ResourceName", &arn)]).await,
        );
        assert!(
            !reported_tags(&after).contains(&(key.to_string(), value.to_string())),
            "case {case:?}: expected the removal to read the key it named, got {after}"
        );
    }
}

/// RULE: a member the request carries no element for is a collection with NO elements, and the
/// operation's own constraint on it refuses the request — reading both spellings does not
/// conjure an element out of a member nothing was sent for.
#[tokio::test]
async fn a_collection_no_element_was_sent_for_is_still_empty() {
    let router = emulator();

    for (case, members) in [
        (
            "no AvailabilityZones member at all",
            vec![
                (
                    "DBCapacityReservationName".to_string(),
                    "emu-no-zones".to_string(),
                ),
                ("Engine".to_string(), ENGINE.to_string()),
                ("DBInstanceClass".to_string(), CLASS.to_string()),
                ("CapacityPerAvailabilityZone".to_string(), "1".to_string()),
            ],
        ),
        (
            "an AvailabilityZones member carrying no index",
            vec![
                (
                    "DBCapacityReservationName".to_string(),
                    "emu-no-index".to_string(),
                ),
                ("Engine".to_string(), ENGINE.to_string()),
                ("DBInstanceClass".to_string(), CLASS.to_string()),
                ("CapacityPerAvailabilityZone".to_string(), "1".to_string()),
                ("AvailabilityZones".to_string(), "us-west-2a".to_string()),
            ],
        ),
    ] {
        let refused = expect_error(
            case,
            create_in(&router, REGION, &members).await,
            400,
            "InvalidParameterValue",
        );
        let message = text(&refused, "Message");
        assert!(
            message.to_lowercase().contains("availabilityzones"),
            "case {case:?}: expected the refusal to name the member no element was sent for, \
             got {message:?}"
        );
    }
}
