// SPDX-License-Identifier: CC0-1.0

//! The PER-PROPERTY and PER-MEMBER detail of the action-type catalog the service publishes
//! itself, over the wire it actually speaks: `awsJson1_1`, `POST /` with
//! `X-Amz-Target: CodePipeline_20150709.ListActionTypes`.
//!
//! Two rules, both about a member the catalog once answered with a constant:
//!
//! * RULE 1 — `ActionConfigurationProperty$key` ("[w]hether the configuration property is
//!   a key") is a `Boolean` with `@default false` that the shape declares `@required`
//!   (`smithy_query query="shape" shape="ActionConfigurationProperty"`), so it is an
//!   attribute of the ONE property it is declared on: a listing reports, for each property
//!   of each action type, the value that action type defines for THAT property, and no
//!   single value explains the whole catalog.
//! * RULE 2 — an action type reports every `ActionTypeSettings` member its provider
//!   publishes. `executionUrlTemplate` "provides a link to the execution entity of the
//!   external action" and `entityUrlTemplate` "a deep link to the resources of the
//!   external system" (`smithy_query query="shape" shape="ActionTypeSettings"`): they are
//!   different pages, so an action type whose provider publishes both reports both.
//!
//! The rows span the owners, the categories and both ends of each flag, and every
//! assertion goes through the router.

use serde_json::{json, Value};

use service_com_amazonaws_codepipeline_codepipeline_20150709::state::BUILT_IN_ACTION_TYPES;

use crate::pipeline_lifecycle::Emulator;

/// Every action type the listing reports for `owner`, read in `region`.
async fn published(emulator: &Emulator, region: &str, owner: Option<&str>) -> Vec<Value> {
    let body = match owner {
        None => json!({}),
        Some(owner) => json!({"actionOwnerFilter": owner}),
    };
    let answer = emulator
        .ok_addressed(region, None, "ListActionTypes", &body)
        .await;
    assert_eq!(
        answer.get("nextToken"),
        None,
        "the whole catalog fits one page, got {answer}"
    );
    answer["actionTypes"]
        .as_array()
        .unwrap_or_else(|| panic!("actionTypes is a list, got {answer}"))
        .clone()
}

/// The one entry the listing reports for `(category, owner, provider, version)`.
async fn entry(emulator: &Emulator, id: (&str, &str, &str, &str), region: &str) -> Value {
    let listed = published(emulator, region, Some(id.1)).await;
    let found: Vec<&Value> = listed
        .iter()
        .filter(|entry| {
            entry["id"]["category"] == json!(id.0)
                && entry["id"]["owner"] == json!(id.1)
                && entry["id"]["provider"] == json!(id.2)
                && entry["id"]["version"] == json!(id.3)
        })
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {id:?}: the catalog reports this action type exactly once, got {listed:?}"
    );
    found[0].clone()
}

/// One row of [`KEYED_PROPERTIES`]: a published action type and, for every configuration
/// property it reports, whether its provider defines that property as a key.
struct Row {
    case: &'static str,
    id: (&'static str, &'static str, &'static str, &'static str),
    /// `(name, key)` per property, in the order the entry publishes them.
    properties: &'static [(&'static str, bool)],
}

/// Source: the catalog table in `state::built_in_catalog`, which states for each entry
/// where its detail comes from — the entries whose detail the service's own catalog is
/// observed to publish (`Source/AWS/S3`, `Source/ThirdParty/GitHub`,
/// `Test/ThirdParty/GhostInspector`) report the flag both ways and not by owner, and the
/// others follow the reading that table records. The rows differ along the owner, the
/// category, the number of properties and both values of the flag; two of them
/// (`Approval/AWS/Manual`, `Source/ThirdParty/GitHub`) are entries the report that asked
/// for this rule did not cite.
const KEYED_PROPERTIES: &[Row] = &[
    Row {
        case: "a source action the service itself runs, whose properties are all keys",
        id: ("Source", "AWS", "S3", "1"),
        properties: &[
            ("S3Bucket", true),
            ("S3ObjectKey", true),
            ("PollForSourceChanges", true),
            ("AllowOverrideForS3ObjectKey", true),
        ],
    },
    Row {
        case: "an invoke action the service itself runs",
        id: ("Invoke", "AWS", "Lambda", "1"),
        properties: &[("FunctionName", true), ("UserParameters", true)],
    },
    Row {
        case: "an approval gate, which publishes no deep link at all",
        id: ("Approval", "AWS", "Manual", "1"),
        properties: &[
            ("NotificationArn", true),
            ("CustomData", true),
            ("ExternalEntityLink", true),
        ],
    },
    Row {
        case: "a partner test integration, none of whose properties is a key",
        id: ("Test", "ThirdParty", "GhostInspector", "1"),
        properties: &[
            ("ClientId", false),
            ("ClientToken", false),
            ("TestId", false),
            ("ExtraParams", false),
        ],
    },
    Row {
        case: "a partner source integration, whose repository parameters are its keys",
        id: ("Source", "ThirdParty", "GitHub", "1"),
        properties: &[
            ("Owner", true),
            ("Repo", true),
            ("Branch", true),
            ("OAuthToken", false),
            ("PollForSourceChanges", true),
        ],
    },
];

/// RULE 1: each published property reports the `key` its own action type defines for it.
#[tokio::test]
async fn each_published_property_reports_the_key_its_action_type_defines() {
    let emulator = Emulator::served_at(None);
    for row in KEYED_PROPERTIES {
        let found = entry(&emulator, row.id, "us-west-2").await;
        let reported: Vec<(String, bool)> = found["actionConfigurationProperties"]
            .as_array()
            .unwrap_or_else(|| panic!("case {:?}: properties are a list, got {found}", row.case))
            .iter()
            .map(|property| {
                (
                    property["name"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("case {:?}: a name is a string, got {property}", row.case)
                        })
                        .to_string(),
                    property["key"].as_bool().unwrap_or_else(|| {
                        panic!("case {:?}: key is a boolean, got {property}", row.case)
                    }),
                )
            })
            .collect();
        let expected: Vec<(String, bool)> = row
            .properties
            .iter()
            .map(|(name, key)| ((*name).to_string(), *key))
            .collect();
        assert_eq!(
            reported, expected,
            "case {:?}: expected these properties and their key flags, got {found}",
            row.case
        );
    }
}

/// RULE 1 as the invariant it exists for: `key` is not one value for the whole catalog, so
/// the published set reports it BOTH ways — a constant could satisfy neither half.
#[tokio::test]
async fn the_published_catalog_reports_key_both_ways() {
    let emulator = Emulator::served_at(None);
    let listed = published(&emulator, "us-east-1", None).await;
    let flags: Vec<bool> = listed
        .iter()
        .flat_map(|entry| {
            entry["actionConfigurationProperties"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|property| property["key"].as_bool())
                .collect::<Vec<bool>>()
        })
        .collect();
    for wanted in [true, false] {
        assert!(
            flags.contains(&wanted),
            "case {wanted}: the catalog publishes a property whose key is {wanted}, got \
             {flags:?} from {listed:?}"
        );
    }
}

/// RULE 1, over a registration the CALLER makes: the flag a create declared per property
/// is the flag the listing reports for that property, so neither view answers from a
/// constant.
#[tokio::test]
async fn a_registered_action_type_reports_the_key_of_each_property_it_declared() {
    let emulator = Emulator::served_at(None);
    // Rows differ in which properties are keys: the first, the last, all, none.
    let declared = [
        ("only the first property is a key", "First-Key", [true, false, false]),
        ("only the last property is a key", "Last-Key", [false, false, true]),
        ("every property is a key", "All-Keys", [true, true, true]),
        ("no property is a key", "No-Keys", [false, false, false]),
    ];

    for (case, provider, keys) in declared {
        let properties: Vec<Value> = keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                json!({
                    "name": format!("P{index}"),
                    "required": false,
                    "key": key,
                    "secret": false,
                    "queryable": false,
                })
            })
            .collect();
        emulator
            .ok(
                "CreateCustomActionType",
                &json!({
                    "category": "Test",
                    "provider": provider,
                    "version": "1",
                    "configurationProperties": properties,
                    "inputArtifactDetails": {"minimumCount": 0, "maximumCount": 1},
                    "outputArtifactDetails": {"minimumCount": 0, "maximumCount": 1},
                }),
            )
            .await;

        let found = entry(&emulator, ("Test", "Custom", provider, "1"), "us-east-1").await;
        let reported: Vec<bool> = found["actionConfigurationProperties"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: properties are a list, got {found}"))
            .iter()
            .filter_map(|property| property["key"].as_bool())
            .collect();
        assert_eq!(
            reported,
            keys.to_vec(),
            "case {case:?}: expected the declared key flags, got {found}"
        );
    }
}

/// One row of [`an_action_type_reports_every_settings_member_its_provider_publishes`]: a
/// published action type and the `ActionTypeSettings` members it reports.
struct SettingsRow {
    case: &'static str,
    id: (&'static str, &'static str, &'static str, &'static str),
    /// The members it publishes, by name.
    members: &'static [&'static str],
}

/// The rows of that table.
const SETTINGS_ROWS: &[SettingsRow] = &[
    SettingsRow {
        case: "an invoke action, whose run is viewed in another service's console",
        id: ("Invoke", "AWS", "Lambda", "1"),
        members: &["entityUrlTemplate", "executionUrlTemplate"],
    },
    SettingsRow {
        case: "a build action, whose run is viewed in its own console",
        id: ("Build", "AWS", "CodeBuild", "1"),
        members: &["entityUrlTemplate", "executionUrlTemplate"],
    },
    SettingsRow {
        case: "a source action with one page",
        id: ("Source", "AWS", "CodeCommit", "1"),
        members: &["entityUrlTemplate"],
    },
    SettingsRow {
        case: "a partner integration with a sign-up page too",
        id: ("Test", "ThirdParty", "GhostInspector", "1"),
        members: &[
            "entityUrlTemplate",
            "executionUrlTemplate",
            "thirdPartyConfigurationUrl",
        ],
    },
    SettingsRow {
        case: "an approval gate, whose resource is the request itself",
        id: ("Approval", "AWS", "Manual", "1"),
        members: &[],
    },
];

/// RULE 2: an action type whose provider publishes both a resource page and a page for the
/// run reports both members, each as the TEMPLATE the provider publishes.
#[tokio::test]
async fn an_action_type_reports_every_settings_member_its_provider_publishes() {
    let emulator = Emulator::served_at(None);

    // Rows span the owners and the categories, and differ in how many members they
    // carry: two console links, two console links in another category, one page, a
    // partner's three pages, and none at all.
    let region = "eu-central-1";
    for SettingsRow { case, id, members } in SETTINGS_ROWS {
        let found = entry(&emulator, *id, region).await;
        let mut reported: Vec<&str> = found["settings"]
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: settings are a structure, got {found}"))
            .keys()
            .map(String::as_str)
            .collect();
        reported.sort_unstable();
        let mut wanted = members.to_vec();
        wanted.sort_unstable();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected exactly these settings members, got {found}"
        );
    }

    // The two pages the invoke action publishes are DIFFERENT pages, each a template
    // naming the function the action is configured with and the Region the console that
    // follows it is read in — reported as the placeholders the service publishes, which no
    // read of the catalog resolves.
    let lambda = entry(&emulator, ("Invoke", "AWS", "Lambda", "1"), region).await;
    let links: Vec<&str> = ["entityUrlTemplate", "executionUrlTemplate"]
        .iter()
        .map(|member| {
            lambda["settings"][member]
                .as_str()
                .unwrap_or_else(|| panic!("the invoke action publishes {member}, got {lambda}"))
        })
        .collect();
    assert_ne!(
        links[0], links[1],
        "the resource page and the run page are different pages, got {links:?}"
    );
    for link in &links {
        assert!(
            link.contains("{Region}") && link.contains("{Config:FunctionName}"),
            "the published link {link:?} names the Region and the function the action \
             configures with the placeholders a console resolves"
        );
        assert!(
            !link.contains(region),
            "the published link {link:?} is a template, so no Region the catalog was read \
             for is written into it"
        );
    }
}

/// RULE 2 as an invariant over the whole catalog: every member an entry holds is reported,
/// and no member it holds none for is invented — so the projection drops nothing.
#[tokio::test]
async fn every_member_the_catalog_holds_is_reported_and_no_other() {
    let emulator = Emulator::served_at(None);
    let region = "ap-southeast-2";
    let listed = published(&emulator, region, None).await;
    assert_eq!(
        listed.len(),
        BUILT_IN_ACTION_TYPES.len(),
        "the listing reports every published action type, got {listed:?}"
    );

    for (reported, held) in listed.iter().zip(BUILT_IN_ACTION_TYPES.iter()) {
        let case = format!(
            "{}/{}/{}/{}",
            held.category, held.owner, held.provider, held.version
        );
        let mut wanted: Vec<&str> = [
            ("entityUrlTemplate", held.entity_url_template),
            ("executionUrlTemplate", held.execution_url_template),
            ("revisionUrlTemplate", held.revision_url_template),
            (
                "thirdPartyConfigurationUrl",
                held.third_party_configuration_url,
            ),
        ]
        .into_iter()
        .filter(|(_, template)| template.is_some())
        .map(|(member, _)| member)
        .collect();
        wanted.sort_unstable();
        let mut members: Vec<&str> = reported["settings"]
            .as_object()
            .unwrap_or_else(|| panic!("case {case}: settings are a structure, got {reported}"))
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(
            members, wanted,
            "case {case}: expected exactly the members the catalog holds, got {reported}"
        );
    }
}
