// SPDX-License-Identifier: CC0-1.0

//! Promoting an identity to an `AppInstanceAdmin`, end to end over HTTP.
//!
//! The RULE pinned here: `CreateAppInstanceAdmin` promotes an identity OF the named app
//! instance that this service HOLDS a record of and persists the promotion, so
//! `DescribeAppInstanceAdmin` reads the same record back — the promoted identity, the app
//! instance it administers and the instant the promotion was recorded — while an ARN that
//! is not an identity of that app instance, an identity of either kind the service does
//! not hold, and an app instance that does not exist are all refused rather than
//! recorded.
//!
//! The table spans what the rule generalises over: the kind of identity promoted (a stored
//! `AppInstanceUser`, a stored `AppInstanceBot`, a stored bot carrying no name at all),
//! each way the request can name something absent, and the number of times the same
//! promotion is requested.
//!
//! The second test here pins the other half of that rule: only the two identity KINDS of
//! the app instance — an `AppInstanceUser` and an `AppInstanceBot` — may be promoted, so an
//! ARN that hangs under the same app instance under any other segment names no identity and
//! is refused.
//!
//! The third pins the EXISTENCE half for both kinds together: an identity-shaped ARN this
//! service holds no live record of promotes nothing, however it came to be missing.

use serde_json::{json, Value};

use crate::app_instance_bots::{bot, unnamed_bot};
use crate::app_instance_lifecycle::{uri_encode, Emulator};

/// The identities one app instance of this suite holds, which a table row builds the ARN
/// it promotes from.
#[derive(Debug)]
struct Identities {
    /// The app instance every identity below hangs off.
    app_instance: String,
    /// A stored `AppInstanceUser`, named `alice`.
    user: String,
    /// A stored `AppInstanceBot`, named `greeter`.
    bot: String,
    /// A stored `AppInstanceBot` created with no `Name` at all.
    unnamed_bot: String,
}

/// One row of the promotion table: what is promoted over which app instance, and the
/// status the service answers with.
#[derive(Debug)]
struct PromotionCase {
    label: &'static str,
    /// How the admin ARN is built from the identities the app instance holds.
    admin_arn: fn(&Identities) -> String,
    /// How the app instance ARN is built from the stored one.
    app_instance_arn: fn(&str) -> String,
    expected_status: u16,
    /// The error `Code` the refusal carries, for a row that is refused.
    expected_code: Option<&'static str>,
    /// The `Name` the promoted identity's record carries, for a row that is served.
    expected_name: Option<&'static str>,
}

async fn promote(emulator: &Emulator, app_instance_arn: &str, admin_arn: &str) -> (u16, Value) {
    emulator
        .call(
            "POST",
            &format!("/app-instances/{}/admins", uri_encode(app_instance_arn)),
            Some(json!({ "AppInstanceAdminArn": admin_arn })),
        )
        .await
}

async fn describe_admin(
    emulator: &Emulator,
    app_instance_arn: &str,
    admin_arn: &str,
) -> (u16, Value) {
    emulator
        .call(
            "GET",
            &format!(
                "/app-instances/{}/admins/{}",
                uri_encode(app_instance_arn),
                uri_encode(admin_arn)
            ),
            None,
        )
        .await
}

#[tokio::test]
async fn an_app_instance_admin_is_promoted_and_read_back() {
    let cases = [
        PromotionCase {
            label: "a stored AppInstanceUser of the app instance",
            admin_arn: |held| held.user.clone(),
            app_instance_arn: |instance| instance.to_string(),
            expected_status: 201,
            expected_code: None,
            expected_name: Some("alice"),
        },
        PromotionCase {
            label: "a stored AppInstanceBot of the app instance",
            admin_arn: |held| held.bot.clone(),
            app_instance_arn: |instance| instance.to_string(),
            expected_status: 201,
            expected_code: None,
            expected_name: Some("greeter"),
        },
        PromotionCase {
            label: "a stored AppInstanceBot created with no Name",
            admin_arn: |held| held.unnamed_bot.clone(),
            app_instance_arn: |instance| instance.to_string(),
            expected_status: 201,
            expected_code: None,
            expected_name: None,
        },
        PromotionCase {
            label: "an AppInstanceUser the service does not hold",
            admin_arn: |held| format!("{}/user/nobody", held.app_instance),
            app_instance_arn: |instance| instance.to_string(),
            expected_status: 400,
            expected_code: Some("NotFound"),
            expected_name: None,
        },
        PromotionCase {
            label: "an AppInstanceBot the service does not hold",
            admin_arn: |held| format!("{}/bot/never-created", held.app_instance),
            app_instance_arn: |instance| instance.to_string(),
            expected_status: 400,
            expected_code: Some("NotFound"),
            expected_name: None,
        },
        PromotionCase {
            label: "an identity of another app instance",
            admin_arn: |_held| {
                "arn:aws:chime:us-west-2:111122223333:app-instance/other/user/alice".to_string()
            },
            app_instance_arn: |instance| instance.to_string(),
            expected_status: 400,
            expected_code: Some("BadRequest"),
            expected_name: None,
        },
        PromotionCase {
            label: "an app instance that does not exist",
            admin_arn: |held| format!("{}/user/alice", held.app_instance),
            app_instance_arn: |_instance| {
                "arn:aws:chime:us-west-2:111122223333:app-instance/absent".to_string()
            },
            expected_status: 400,
            expected_code: Some("NotFound"),
            expected_name: None,
        },
    ];

    let emulator = Emulator::new();
    let instance = emulator.app_instance("admins", "admins-token").await;
    let held = Identities {
        app_instance: instance.clone(),
        user: emulator.user(&instance, "alice", "alice-token").await,
        bot: bot(&emulator, &instance, "greeter-token", "greeter").await,
        unnamed_bot: unnamed_bot(&emulator, &instance, "unnamed-bot-token").await,
    };

    for case in &cases {
        let app_instance_arn = (case.app_instance_arn)(&instance);
        let admin_arn = (case.admin_arn)(&held);
        let (status, body) = promote(&emulator, &app_instance_arn, &admin_arn).await;
        assert_eq!(
            status, case.expected_status,
            "case {:?}: CreateAppInstanceAdmin must answer {}, got {status} {body:?}",
            case.label, case.expected_status
        );
        if let Some(code) = case.expected_code {
            assert_eq!(
                body["Code"].as_str(),
                Some(code),
                "case {:?}: wrong refusal Code, body {body:?}",
                case.label
            );
            // A refused promotion is not recorded, so nothing reads it back: the read of
            // a grant this service holds no record of is the permanent refusal.
            let (described, described_body) =
                describe_admin(&emulator, &app_instance_arn, &admin_arn).await;
            assert_eq!(
                (described, described_body["Code"].as_str()),
                (403, Some("Forbidden")),
                "case {:?}: a refused promotion must not be readable, got {described} {described_body:?}",
                case.label
            );
            continue;
        }

        assert_eq!(
            body["AppInstanceArn"].as_str(),
            Some(app_instance_arn.as_str()),
            "case {:?}: wrong AppInstanceArn in the promotion, body {body:?}",
            case.label
        );
        assert_eq!(
            body["AppInstanceAdmin"]["Arn"].as_str(),
            Some(admin_arn.as_str()),
            "case {:?}: wrong promoted identity, body {body:?}",
            case.label
        );

        let (described, described_body) =
            describe_admin(&emulator, &app_instance_arn, &admin_arn).await;
        assert_eq!(
            described, 200,
            "case {:?}: DescribeAppInstanceAdmin must answer 200, got {described} {described_body:?}",
            case.label
        );
        let admin = &described_body["AppInstanceAdmin"];
        assert_eq!(
            admin["Admin"]["Arn"].as_str(),
            Some(admin_arn.as_str()),
            "case {:?}: wrong Admin.Arn, got {:?}",
            case.label,
            admin["Admin"]
        );
        assert_eq!(
            admin["AppInstanceArn"].as_str(),
            Some(app_instance_arn.as_str()),
            "case {:?}: wrong AppInstanceArn, got {:?}",
            case.label,
            admin["AppInstanceArn"]
        );
        assert!(
            admin["CreatedTimestamp"].is_number(),
            "case {:?}: CreatedTimestamp must be set, got {:?}",
            case.label,
            admin["CreatedTimestamp"]
        );
        assert_eq!(
            admin["Admin"].get("Name").and_then(Value::as_str),
            case.expected_name,
            "case {:?}: wrong Admin.Name, got {:?}",
            case.label,
            admin["Admin"].get("Name")
        );

        // Promotion is a SET: repeating the request neither duplicates the record nor
        // moves the instant it reports.
        let first_timestamp = admin["CreatedTimestamp"].clone();
        for repeat in 1..=2 {
            let (again, again_body) = promote(&emulator, &app_instance_arn, &admin_arn).await;
            assert_eq!(
                again, 201,
                "case {:?}: repeat {repeat} of the promotion must answer 201, got {again} {again_body:?}",
                case.label
            );
        }
        let (_, after) = describe_admin(&emulator, &app_instance_arn, &admin_arn).await;
        assert_eq!(
            after["AppInstanceAdmin"]["CreatedTimestamp"], first_timestamp,
            "case {:?}: a repeated promotion must keep the first CreatedTimestamp, got {:?}",
            case.label, after["AppInstanceAdmin"]["CreatedTimestamp"]
        );
    }
}

/// The ARNs of the administrators `ListAppInstanceAdmins` reports for one app instance.
async fn list_admin_arns(emulator: &Emulator, app_instance_arn: &str) -> Vec<String> {
    let (status, body) = emulator
        .call(
            "GET",
            &format!("/app-instances/{}/admins", uri_encode(app_instance_arn)),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "ListAppInstanceAdmins must answer 200, got {status} {body:?}"
    );
    body["AppInstanceAdmins"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|entry| entry["Admin"]["Arn"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the promotable-ARN table: an ARN a promotion names, and whether it names an
/// identity of the app instance at all.
#[derive(Debug)]
struct IdentityKindCase {
    label: &'static str,
    /// The admin ARN, built from the identities the app instance holds.
    admin_arn: fn(&Identities) -> String,
    /// Whether the ARN names an identity of that app instance, and so may be promoted.
    promotable: bool,
}

/// RULE: only an ARN that names an IDENTITY of the given app instance — an
/// `AppInstanceUser` (`<AppInstanceArn>/user/<id>`) or an `AppInstanceBot`
/// (`<AppInstanceArn>/bot/<id>`) — may be promoted to an administrator of it; every other
/// ARN, including one that hangs under the same app instance beneath a segment belonging
/// to another service, is refused and recorded nowhere.
///
/// The table spans what the rule generalises over: the child segment (the two identity
/// segments, a sibling service's segment, a segment of neither kind, near misses of the
/// identity segments), the DEPTH of the path under the instance (the instance itself, a
/// segment with no id, an identity path with a deeper child), and whether this service
/// holds a record for the identity named.
#[tokio::test]
async fn only_an_identity_of_the_app_instance_can_be_promoted() {
    // The identity segments an app instance's children hang off — `user` and `bot` — are
    // this service's own, named by the crate's `state::names_identity_resource`; a sibling
    // service's resource (Chime SDK Messaging's `channel`) hangs off the same app instance
    // under a segment of its own and names no identity.
    let cases = [
        IdentityKindCase {
            label: "a stored AppInstanceUser of the app instance",
            admin_arn: |held| held.user.clone(),
            promotable: true,
        },
        IdentityKindCase {
            label: "a stored AppInstanceBot of the app instance",
            admin_arn: |held| held.bot.clone(),
            promotable: true,
        },
        IdentityKindCase {
            label: "a Chime SDK Messaging channel under the same app instance",
            admin_arn: |held| format!("{}/channel/abc", held.app_instance),
            promotable: false,
        },
        IdentityKindCase {
            label: "a resource nested under a sibling service's channel",
            admin_arn: |held| format!("{}/channel/abc/message/1", held.app_instance),
            promotable: false,
        },
        IdentityKindCase {
            label: "a child segment of neither identity kind",
            admin_arn: |held| format!("{}/admin/alice", held.app_instance),
            promotable: false,
        },
        IdentityKindCase {
            label: "a near miss of the user segment",
            admin_arn: |held| format!("{}/users/alice", held.app_instance),
            promotable: false,
        },
        IdentityKindCase {
            label: "a near miss of the bot segment",
            admin_arn: |held| format!("{}/bots/helper", held.app_instance),
            promotable: false,
        },
        IdentityKindCase {
            label: "a path deeper than an identity of the app instance",
            admin_arn: |held| format!("{}/endpoint/e1", held.user),
            promotable: false,
        },
        IdentityKindCase {
            label: "the user segment with no identity id",
            admin_arn: |held| format!("{}/user", held.app_instance),
            promotable: false,
        },
        IdentityKindCase {
            label: "the bot segment with an empty identity id",
            admin_arn: |held| format!("{}/bot/", held.app_instance),
            promotable: false,
        },
        IdentityKindCase {
            label: "the app instance's own ARN",
            admin_arn: |held| held.app_instance.clone(),
            promotable: false,
        },
    ];

    let emulator = Emulator::new();
    let instance = emulator.app_instance("identity-kinds", "tok-ik").await;
    let held = Identities {
        app_instance: instance.clone(),
        user: emulator.user(&instance, "alice", "tok-ik-alice").await,
        bot: bot(&emulator, &instance, "tok-ik-bot", "greeter").await,
        unnamed_bot: unnamed_bot(&emulator, &instance, "tok-ik-unnamed").await,
    };

    let mut promoted: Vec<String> = Vec::new();
    for case in &cases {
        let admin_arn = (case.admin_arn)(&held);
        let (status, body) = promote(&emulator, &instance, &admin_arn).await;
        if case.promotable {
            assert_eq!(
                status, 201,
                "case {:?}: an identity of the app instance must be promoted, got {status} {body:?}",
                case.label
            );
            assert_eq!(
                body["AppInstanceAdmin"]["Arn"].as_str(),
                Some(admin_arn.as_str()),
                "case {:?}: wrong promoted identity, body {body:?}",
                case.label
            );
            promoted.push(admin_arn.clone());
        } else {
            assert_eq!(
                status, 400,
                "case {:?}: an ARN that names no identity of the app instance must be refused, got {status} {body:?}",
                case.label
            );
            assert_eq!(
                body["Code"].as_str(),
                Some("BadRequest"),
                "case {:?}: wrong refusal Code, body {body:?}",
                case.label
            );

            // A refused promotion is recorded nowhere, so neither read reports it.
            let (described, described_body) = describe_admin(&emulator, &instance, &admin_arn).await;
            assert_eq!(
                (described, described_body["Code"].as_str()),
                (403, Some("Forbidden")),
                "case {:?}: a refused promotion must not be readable, got {described} {described_body:?}",
                case.label
            );
        }

        let mut listed = list_admin_arns(&emulator, &instance).await;
        listed.sort();
        let mut expected = promoted.clone();
        expected.sort();
        assert_eq!(
            listed, expected,
            "case {:?}: expected exactly the promoted identities listed, got {listed:?}",
            case.label
        );
    }
}

/// Which of the two identity kinds a row of the existence table promotes.
#[derive(Debug, Clone, Copy)]
enum IdentityKind {
    AppInstanceUser,
    AppInstanceBot,
}

impl IdentityKind {
    /// The resource name a refusal of an absent identity of this kind spells, as the
    /// model names the shape (`smithy_query(query="operation",
    /// operation="DescribeAppInstanceUser,DescribeAppInstanceBot")`: `AppInstanceUser`
    /// and `AppInstanceBot`).
    fn resource_name(self) -> &'static str {
        match self {
            Self::AppInstanceUser => "AppInstanceUser",
            Self::AppInstanceBot => "AppInstanceBot",
        }
    }

    /// The collection the identity of this kind is addressed under.
    fn collection(self) -> &'static str {
        match self {
            Self::AppInstanceUser => "app-instance-users",
            Self::AppInstanceBot => "app-instance-bots",
        }
    }

    /// The `/`-separated segment an identity of this kind hangs off its app instance by.
    fn segment(self) -> &'static str {
        match self {
            Self::AppInstanceUser => "user",
            Self::AppInstanceBot => "bot",
        }
    }
}

/// How the identity a row promotes came to be missing — or, for a control row, to be
/// there.
#[derive(Debug, Clone, Copy)]
enum Existence {
    /// The identity is created and left alone: the row is served.
    Held,
    /// No create at all: the ARN is built from the app instance's.
    NeverCreated,
    /// Created, then deleted on its own under a live app instance.
    Deleted,
    /// Created, then taken away by the delete of the app instance it hung off.
    AppInstanceDeleted,
}

/// RULE: only an identity the service HOLDS can be promoted — `CreateAppInstanceAdmin`
/// records a grant to an `AppInstanceUser` or `AppInstanceBot` record of the named app
/// instance, so an identity-shaped ARN it resolves to no live record for is refused
/// (`BadRequestException` carrying `NotFound`, or the permanent refusal when the app
/// instance itself is gone) and recorded nowhere.
///
/// The table spans what the rule generalises over: the identity KIND named (both of them,
/// the bot kind being the one the user kind was already checked for) and HOW the record is
/// missing (never created, deleted on its own, taken away with its app instance), with a
/// held identity of each kind as the control.
#[tokio::test]
async fn only_an_identity_this_service_holds_can_be_promoted() {
    let cases = [
        (IdentityKind::AppInstanceUser, Existence::Held),
        (IdentityKind::AppInstanceBot, Existence::Held),
        (IdentityKind::AppInstanceUser, Existence::NeverCreated),
        (IdentityKind::AppInstanceBot, Existence::NeverCreated),
        (IdentityKind::AppInstanceUser, Existence::Deleted),
        (IdentityKind::AppInstanceBot, Existence::Deleted),
        (IdentityKind::AppInstanceUser, Existence::AppInstanceDeleted),
        (IdentityKind::AppInstanceBot, Existence::AppInstanceDeleted),
    ];

    for (row, (kind, existence)) in cases.iter().enumerate() {
        let label = format!("{kind:?} that is {existence:?}");
        // One app instance per row, so a row that deletes its instance cannot change what
        // the next row promotes.
        let emulator = Emulator::new();
        let instance = emulator
            .app_instance(&format!("holds-{row}"), &format!("tok-holds-{row}"))
            .await;
        // A second, untouched administrator of the same app instance: a refused promotion
        // must leave the grants the instance already holds exactly as they were.
        let bystander = emulator
            .user(&instance, "bystander", &format!("tok-holds-{row}-bystander"))
            .await;
        let (status, body) = promote(&emulator, &instance, &bystander).await;
        assert_eq!(
            status, 201,
            "case {label:?}: the bystander's promotion must answer 201, got {status} {body:?}"
        );

        let admin_arn = match existence {
            Existence::NeverCreated => {
                format!("{instance}/{}/never-created", kind.segment())
            }
            _ => match kind {
                IdentityKind::AppInstanceUser => {
                    emulator
                        .user(&instance, "promoted", &format!("tok-holds-{row}-id"))
                        .await
                }
                IdentityKind::AppInstanceBot => {
                    bot(
                        &emulator,
                        &instance,
                        &format!("tok-holds-{row}-id"),
                        "promoted",
                    )
                    .await
                }
            },
        };

        match existence {
            Existence::Held | Existence::NeverCreated => {}
            Existence::Deleted => {
                let (status, body) = emulator
                    .call(
                        "DELETE",
                        &format!("/{}/{}", kind.collection(), uri_encode(&admin_arn)),
                        None,
                    )
                    .await;
                assert_eq!(
                    status, 204,
                    "case {label:?}: deleting the identity must answer 204, got {status} {body:?}"
                );
            }
            Existence::AppInstanceDeleted => {
                let (status, body) = emulator
                    .call(
                        "DELETE",
                        &format!("/app-instances/{}", uri_encode(&instance)),
                        None,
                    )
                    .await;
                assert_eq!(
                    status, 204,
                    "case {label:?}: deleting the app instance must answer 204, got {status} \
                     {body:?}"
                );
            }
        }

        let (status, body) = promote(&emulator, &instance, &admin_arn).await;
        match existence {
            Existence::Held => {
                assert_eq!(
                    status, 201,
                    "case {label:?}: a held identity must be promoted, got {status} {body:?}"
                );
                assert_eq!(
                    body["AppInstanceAdmin"]["Arn"].as_str(),
                    Some(admin_arn.as_str()),
                    "case {label:?}: wrong promoted identity, got {body:?}"
                );
                let (described, described_body) =
                    describe_admin(&emulator, &instance, &admin_arn).await;
                assert_eq!(
                    described, 200,
                    "case {label:?}: the promotion must read back, got {described} \
                     {described_body:?}"
                );
                continue;
            }
            // An identity the app instance's own delete took away is addressed through an
            // app instance this service no longer holds, which is the refusal every
            // instance-keyed request of a deleted instance earns.
            Existence::AppInstanceDeleted => {
                assert_eq!(
                    (status, body["Code"].as_str()),
                    (403, Some("Forbidden")),
                    "case {label:?}: promoting under a deleted app instance must be refused, \
                     got {status} {body:?}"
                );
            }
            Existence::NeverCreated | Existence::Deleted => {
                assert_eq!(
                    (status, body["Code"].as_str(), body["Message"].as_str()),
                    (
                        400,
                        Some("NotFound"),
                        Some(
                            format!("{} {admin_arn} does not exist", kind.resource_name()).as_str()
                        )
                    ),
                    "case {label:?}: an identity this service does not hold must be refused as \
                     absent, got {status} {body:?}"
                );
            }
        }

        // The refused promotion was recorded nowhere: the read of that grant is refused,
        // and the listing still reports exactly the grant the instance already held. A
        // deleted app instance refuses both reads outright, which the suites pinning that
        // refusal cover, so only a live instance's listing is read here.
        let (described, described_body) = describe_admin(&emulator, &instance, &admin_arn).await;
        assert_eq!(
            (described, described_body["Code"].as_str()),
            (403, Some("Forbidden")),
            "case {label:?}: a refused promotion must not be readable, got {described} \
             {described_body:?}"
        );
        if !matches!(existence, Existence::AppInstanceDeleted) {
            let listed = list_admin_arns(&emulator, &instance).await;
            assert_eq!(
                listed,
                vec![bystander.clone()],
                "case {label:?}: expected only the bystander's grant listed, got {listed:?}"
            );
        }
    }
}

