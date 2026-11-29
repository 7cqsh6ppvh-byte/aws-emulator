// SPDX-License-Identifier: CC0-1.0

//! Demoting an `AppInstanceAdmin` with `DeleteAppInstanceAdmin`, end to end over HTTP.
//!
//! The RULE pinned here: a request scoped to an app instance this service holds drops any
//! recorded promotion of the named identity and answers the modelled 204 — whether the
//! directory held a promotion or not, and however many times the request is repeated —
//! leaving the identity itself in place, while a request scoped to an app instance this
//! service does not hold is refused: an app instance that never existed as absent, and one
//! that was DELETED as a request the caller may no longer make.
//!
//! The table spans what the rule generalises over: whether a promotion exists at all, the
//! kind of identity named (a stored `AppInstanceUser`, a stored `AppInstanceBot`, an ARN
//! that is no identity of the app instance), the number
//! of times the demotion is requested, and an app instance that does not exist; the tail of
//! the test covers the deleted app instance, which only a delete can reach.
//!
//! The tests after it pin the OTHER ways a promotion ends: a promotion is a record of one
//! identity administering one app instance, so DELETING either side drops it. The rule they
//! pin is that a promotion lasts exactly as long as both sides of it — `DeleteAppInstance`
//! drops every promotion of that instance from the shared directory and no read of one is
//! served from a record a delete left behind, whether the delete ran before the read or
//! concurrently with it, and deleting the promoted identity drops the promotions held for
//! it.
//!
//! The last test pins the same rule from the WRITER's side: the existence a promotion is
//! refused on and the record it writes come from one snapshot of this service's store, so a
//! delete of either side of a promotion is ordered either before the promotion — which is
//! then refused — or after it — which then takes the promotion with it, leaving the shared
//! directory with no promotion of a resource this service no longer holds.
//!
//! The test at the end of the file pins that the cascade of the delete is what makes a later
//! read of one of those promotions unserveable: because the RECORD is gone, no read is served
//! from one however many app instances were deleted in between — including past the point
//! where this store has forgotten the deletion itself and the instance's ARN reads as an
//! unknown one again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkidentity_chimeidentityservice::state::MAX_DELETED_APP_INSTANCES;
use service_common::chime_app_instance_admins::AppInstanceAdminDirectory;

use crate::app_instance_bots::bot;
use crate::app_instance_lifecycle::{uri_encode, Emulator};

/// The one sentence this service's `ForbiddenException` carries, as AWS words it for a
/// request the caller may not make.
const FORBIDDEN_MESSAGE: &str = "You are not allowed to make this request.";

/// One row of the demotion table.
#[derive(Debug)]
struct DemotionCase {
    label: &'static str,
    /// How the admin ARN is built from the app instance ARN, the stored user's ARN and
    /// the stored bot's ARN.
    admin_arn: fn(&str, &str, &str) -> String,
    /// How the app instance ARN the request is scoped to is built from the stored one.
    app_instance_arn: fn(&str) -> String,
    /// Whether the identity is promoted before it is demoted.
    promote_first: bool,
    expected_status: u16,
    /// The error `Code` the refusal carries, for a row that is refused.
    expected_code: Option<&'static str>,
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

async fn demote(emulator: &Emulator, app_instance_arn: &str, admin_arn: &str) -> (u16, Value) {
    emulator
        .call(
            "DELETE",
            &format!(
                "/app-instances/{}/admins/{}",
                uri_encode(app_instance_arn),
                uri_encode(admin_arn)
            ),
            None,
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

/// Every administrator `ListAppInstanceAdmins` reports for one app instance, by ARN.
async fn listed_admins(emulator: &Emulator, app_instance_arn: &str) -> Vec<String> {
    let (status, body) = emulator
        .call(
            "GET",
            &format!("/app-instances/{}/admins", uri_encode(app_instance_arn)),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "ListAppInstanceAdmins({app_instance_arn}) answered {status} {body:?}"
    );
    body["AppInstanceAdmins"]
        .as_array()
        .unwrap_or_else(|| panic!("ListAppInstanceAdmins returned no list: {body:?}"))
        .iter()
        .map(|summary| {
            summary["Admin"]["Arn"]
                .as_str()
                .unwrap_or_else(|| panic!("a listed administrator with no Arn: {summary:?}"))
                .to_string()
        })
        .collect()
}

async fn describe_user(emulator: &Emulator, user_arn: &str) -> (u16, Value) {
    emulator
        .call(
            "GET",
            &format!("/app-instance-users/{}", uri_encode(user_arn)),
            None,
        )
        .await
}

async fn delete_app_instance(emulator: &Emulator, app_instance_arn: &str) -> (u16, Value) {
    emulator
        .call(
            "DELETE",
            &format!("/app-instances/{}", uri_encode(app_instance_arn)),
            None,
        )
        .await
}

async fn list_admins(emulator: &Emulator, app_instance_arn: &str) -> (u16, Value) {
    emulator
        .call(
            "GET",
            &format!("/app-instances/{}/admins", uri_encode(app_instance_arn)),
            None,
        )
        .await
}

/// The administering identities the SHARED app-instance admin directory holds a promotion
/// of over `app_instance_arn`, read from the engine this emulator was built on.
///
/// The directory is the record the role is read from — by this service and by the sibling
/// that honours the role — and no response of this service reports what it holds for an app
/// instance it no longer has, so a record left behind by a delete is only visible here.
fn recorded_admins(emulator: &Emulator, app_instance_arn: &str) -> Vec<String> {
    let directory = emulator.engine().state::<AppInstanceAdminDirectory>();
    let directory = directory.lock();
    directory
        .admins_of(app_instance_arn)
        .into_iter()
        .map(|record| record.admin_arn.clone())
        .collect()
}

/// One row of the delete-cascade table: how many promotions an app instance holds when it
/// is deleted, and of which identity kinds.
#[derive(Debug)]
struct CascadeCase {
    label: &'static str,
    /// The identity children promoted over the app instance before it is deleted, as
    /// `(segment, id)` pairs — `user` for an `AppInstanceUser`, `bot` for an
    /// `AppInstanceBot`, each of which this service stores and so has to hold for the
    /// promotion to be served.
    promoted: &'static [(&'static str, &'static str)],
}

/// RULE: a promotion is a grant OVER one app instance, so it lasts exactly as long as that
/// instance does — deleting the app instance drops every promotion recorded over it from
/// the shared directory, and leaves every other app instance's promotions standing.
///
/// The table spans what the rule generalises over: the number of promotions the deleted
/// instance holds (none, one, several) and the identity kind each names, with a second app
/// instance beside it whose own administrator must survive every row.
#[tokio::test]
async fn deleting_an_app_instance_drops_every_promotion_it_scoped() {
    let cases = [
        CascadeCase {
            label: "an app instance with no promotion at all",
            promoted: &[],
        },
        CascadeCase {
            label: "an app instance with one promoted AppInstanceUser",
            promoted: &[("user", "alice")],
        },
        CascadeCase {
            label: "an app instance with several promotions of both identity kinds",
            promoted: &[("user", "alice"), ("user", "bob"), ("bot", "helper")],
        },
    ];

    let emulator = Emulator::new();
    // The bystander: another app instance, with an administrator of its own that every row
    // must leave administering.
    let bystander = emulator.app_instance("cascade-bystander", "cascade-token-b").await;
    let bystander_admin = emulator
        .user(&bystander, "carol", "cascade-token-b-carol")
        .await;
    let (promoted_bystander, bystander_body) =
        promote(&emulator, &bystander, &bystander_admin).await;
    assert_eq!(
        promoted_bystander, 201,
        "promoting the bystander's administrator must answer 201, got {promoted_bystander} \
         {bystander_body:?}"
    );

    for (row, case) in cases.iter().enumerate() {
        let instance = emulator
            .app_instance(&format!("cascade-{row}"), &format!("cascade-token-{row}"))
            .await;
        let mut admins: Vec<String> = Vec::new();
        for (segment, id) in case.promoted {
            let admin_arn = match *segment {
                // Either identity kind has to EXIST to be promoted, so each row's
                // identities are created under the instance before the promotion.
                "user" => {
                    emulator
                        .user(&instance, id, &format!("cascade-token-{row}-{id}"))
                        .await
                }
                "bot" => {
                    bot(
                        &emulator,
                        &instance,
                        &format!("cascade-token-{row}-{id}"),
                        id,
                    )
                    .await
                }
                other => format!("{instance}/{other}/{id}"),
            };
            let (status, body) = promote(&emulator, &instance, &admin_arn).await;
            assert_eq!(
                status, 201,
                "case {:?}: promoting {admin_arn} must answer 201, got {status} {body:?}",
                case.label
            );
            admins.push(admin_arn);
        }
        let mut recorded = recorded_admins(&emulator, &instance);
        recorded.sort();
        let mut expected = admins.clone();
        expected.sort();
        assert_eq!(
            recorded, expected,
            "case {:?}: expected exactly the promoted identities recorded, got {recorded:?}",
            case.label
        );

        let (deleted, delete_body) = delete_app_instance(&emulator, &instance).await;
        assert_eq!(
            deleted, 204,
            "case {:?}: DeleteAppInstance must answer 204, got {deleted} {delete_body:?}",
            case.label
        );

        // The grant goes with the instance that granted it: nothing is left in the shared
        // directory for any reader of the role to be served from.
        let left_behind = recorded_admins(&emulator, &instance);
        assert!(
            left_behind.is_empty(),
            "case {:?}: expected no promotion left over the deleted app instance, got \
             {left_behind:?}",
            case.label
        );

        // And both reads of a promotion answer the refusal every instance-keyed read of a
        // deleted app instance answers.
        for admin_arn in &admins {
            let (described, described_body) = describe_admin(&emulator, &instance, admin_arn).await;
            assert_eq!(
                (
                    described,
                    described_body["Code"].as_str(),
                    described_body["Message"].as_str()
                ),
                (403, Some("Forbidden"), Some(FORBIDDEN_MESSAGE)),
                "case {:?}: reading {admin_arn} under the deleted app instance must be \
                 refused, got {described} {described_body:?}",
                case.label
            );
        }
        let (listed, listed_body) = list_admins(&emulator, &instance).await;
        assert_eq!(
            (listed, listed_body["Code"].as_str()),
            (403, Some("Forbidden")),
            "case {:?}: listing the administrators of the deleted app instance must be \
             refused, got {listed} {listed_body:?}",
            case.label
        );

        // The bystander is untouched by every row: its promotion is recorded, readable and
        // listed after each delete.
        assert_eq!(
            recorded_admins(&emulator, &bystander),
            vec![bystander_admin.clone()],
            "case {:?}: expected the bystander's promotion kept, got {:?}",
            case.label,
            recorded_admins(&emulator, &bystander)
        );
        let (bystander_read, bystander_read_body) =
            describe_admin(&emulator, &bystander, &bystander_admin).await;
        assert_eq!(
            bystander_read, 200,
            "case {:?}: the bystander's administrator must still be readable, got \
             {bystander_read} {bystander_read_body:?}",
            case.label
        );
        let listed = listed_admins(&emulator, &bystander).await;
        assert_eq!(
            listed,
            vec![bystander_admin.clone()],
            "case {:?}: the bystander's administrator must still be listed, got {listed:?}",
            case.label
        );
    }
}

/// How many concurrent rounds each pairing below is driven over.
///
/// A single round can be served in either order by chance, so the invariant is checked over
/// a run of them; each round is a handful of in-process calls, so the run costs
/// milliseconds.
const CONCURRENT_ROUNDS: usize = 16;

/// Which operation on a promotion is run CONCURRENTLY with the delete of the app instance
/// that scopes it.
#[derive(Debug, Clone, Copy)]
enum Concurrently {
    /// `DescribeAppInstanceAdmin` of a promotion already recorded.
    ReadingThePromotion,
    /// `CreateAppInstanceAdmin` promoting a second identity.
    RecordingAnotherPromotion,
}

/// RULE: every answer an app-instance-admin operation gives comes from ONE snapshot of this
/// service's store and the shared directory, so a `DeleteAppInstance` that runs concurrently
/// with it is ordered either before it or after it: a read either reports the promotion or is
/// refused as a request over a deleted app instance, never a promotion of an app instance
/// whose delete has already been acknowledged, and a promotion recorded alongside the delete
/// never outlives the instance it was granted over.
///
/// The rows span what the rule generalises over: which operation the delete races (a READ of
/// a promotion, a WRITE of another), over a run of rounds so either order is reached.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_app_instance_delete_racing_an_admin_operation_leaves_one_consistent_answer() {
    for pairing in [
        Concurrently::ReadingThePromotion,
        Concurrently::RecordingAnotherPromotion,
    ] {
        let emulator = Arc::new(Emulator::new());
        for round in 0..CONCURRENT_ROUNDS {
            let case = format!("{pairing:?} round {round}");
            let token = format!("race-{pairing:?}-{round}");
            let instance = emulator.app_instance(&format!("race-{round}"), &token).await;
            let alice = emulator.user(&instance, "alice", &format!("{token}-alice")).await;
            let bob = emulator.user(&instance, "bob", &format!("{token}-bob")).await;
            let (promoted, promoted_body) = promote(&emulator, &instance, &alice).await;
            assert_eq!(
                promoted, 201,
                "case {case:?}: the setup promotion must answer 201, got {promoted} \
                 {promoted_body:?}"
            );

            // Set once the delete has ANSWERED, and read by the other call right after its
            // own answer: a caller that has been told the app instance is gone is what
            // makes a later success a stale one.
            let delete_acknowledged = Arc::new(AtomicBool::new(false));

            let deleter = {
                let emulator = Arc::clone(&emulator);
                let instance = instance.clone();
                let acknowledged = Arc::clone(&delete_acknowledged);
                tokio::spawn(async move {
                    let answer = delete_app_instance(&emulator, &instance).await;
                    acknowledged.store(true, Ordering::SeqCst);
                    answer
                })
            };
            let other = {
                let emulator = Arc::clone(&emulator);
                let instance = instance.clone();
                let alice = alice.clone();
                let bob = bob.clone();
                let acknowledged = Arc::clone(&delete_acknowledged);
                tokio::spawn(async move {
                    let answer = match pairing {
                        Concurrently::ReadingThePromotion => {
                            describe_admin(&emulator, &instance, &alice).await
                        }
                        Concurrently::RecordingAnotherPromotion => {
                            promote(&emulator, &instance, &bob).await
                        }
                    };
                    (answer, acknowledged.load(Ordering::SeqCst))
                })
            };

            let (delete_status, delete_body) = deleter.await.expect("the delete task finished");
            let ((status, body), after_the_delete_was_acknowledged) =
                other.await.expect("the concurrent task finished");
            assert_eq!(
                delete_status, 204,
                "case {case:?}: DeleteAppInstance must answer 204, got {delete_status} \
                 {delete_body:?}"
            );

            // Either order is allowed; what is not is a success reported for an app instance
            // the caller racing it was already told is gone.
            let served = match pairing {
                Concurrently::ReadingThePromotion => 200,
                Concurrently::RecordingAnotherPromotion => 201,
            };
            assert!(
                status == served || (status == 403 && body["Code"].as_str() == Some("Forbidden")),
                "case {case:?}: expected either {served} or the 403 Forbidden refusal, got \
                 {status} {body:?}"
            );
            if status == served {
                assert!(
                    !after_the_delete_was_acknowledged,
                    "case {case:?}: expected no success after the delete of its app instance \
                     was acknowledged, got {status} {body:?}"
                );
            }

            // And whichever order the two ran in, the delete has the last word: no promotion
            // of the deleted app instance survives in the shared directory, and every read
            // of one is refused.
            let left_behind = recorded_admins(&emulator, &instance);
            assert!(
                left_behind.is_empty(),
                "case {case:?}: expected no promotion left over the deleted app instance, got \
                 {left_behind:?}"
            );
            for admin_arn in [&alice, &bob] {
                let (described, described_body) =
                    describe_admin(&emulator, &instance, admin_arn).await;
                assert_eq!(
                    (
                        described,
                        described_body["Code"].as_str(),
                        described_body["Message"].as_str()
                    ),
                    (403, Some("Forbidden"), Some(FORBIDDEN_MESSAGE)),
                    "case {case:?}: reading {admin_arn} after the delete must be refused, got \
                     {described} {described_body:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn demoting_an_app_instance_admin_drops_only_its_promotion() {
    let cases = [
        DemotionCase {
            label: "a promoted AppInstanceUser of the app instance",
            admin_arn: |_instance, user, _bot| user.to_string(),
            app_instance_arn: |instance| instance.to_string(),
            promote_first: true,
            expected_status: 204,
            expected_code: None,
        },
        DemotionCase {
            label: "a promoted AppInstanceBot of the app instance",
            admin_arn: |_instance, _user, bot| bot.to_string(),
            app_instance_arn: |instance| instance.to_string(),
            promote_first: true,
            expected_status: 204,
            expected_code: None,
        },
        DemotionCase {
            label: "an AppInstanceUser of the app instance that was never promoted",
            admin_arn: |_instance, user, _bot| user.to_string(),
            app_instance_arn: |instance| instance.to_string(),
            promote_first: false,
            expected_status: 204,
            expected_code: None,
        },
        DemotionCase {
            label: "an AppInstanceBot the service does not hold, and that was never promoted",
            admin_arn: |instance, _user, _bot| format!("{instance}/bot/never-created"),
            app_instance_arn: |instance| instance.to_string(),
            promote_first: false,
            expected_status: 204,
            expected_code: None,
        },
        DemotionCase {
            label: "an ARN that is no identity of the app instance, and was never promoted",
            admin_arn: |_instance, _user, _bot| {
                "arn:aws:chime:us-west-2:111122223333:app-instance/other/user/alice".to_string()
            },
            app_instance_arn: |instance| instance.to_string(),
            promote_first: false,
            expected_status: 204,
            expected_code: None,
        },
        DemotionCase {
            label: "an app instance that does not exist",
            admin_arn: |instance, _user, _bot| format!("{instance}/user/alice"),
            app_instance_arn: |_instance| {
                "arn:aws:chime:us-west-2:111122223333:app-instance/absent".to_string()
            },
            promote_first: false,
            expected_status: 400,
            expected_code: Some("NotFound"),
        },
    ];

    let emulator = Emulator::new();
    let instance = emulator.app_instance("demotions", "demotions-token").await;
    let alice = emulator.user(&instance, "alice", "alice-token").await;
    // A stored bot, so the bot row demotes a promotion the service actually recorded.
    let helper = bot(&emulator, &instance, "demotions-bot-token", "helper").await;
    // A SECOND administrator nothing in the table touches: demoting one promotion must
    // leave every other promotion of the same app instance standing.
    let bob = emulator.user(&instance, "bob", "bob-token").await;
    let (promoted_bob, bob_body) = promote(&emulator, &instance, &bob).await;
    assert_eq!(
        promoted_bob, 201,
        "promoting the bystander must answer 201, got {promoted_bob} {bob_body:?}"
    );

    for case in &cases {
        let app_instance_arn = (case.app_instance_arn)(&instance);
        let admin_arn = (case.admin_arn)(&instance, &alice, &helper);

        if case.promote_first {
            let (status, body) = promote(&emulator, &app_instance_arn, &admin_arn).await;
            assert_eq!(
                status, 201,
                "case {:?}: the setup promotion must answer 201, got {status} {body:?}",
                case.label
            );
            let (described, described_body) =
                describe_admin(&emulator, &app_instance_arn, &admin_arn).await;
            assert_eq!(
                described, 200,
                "case {:?}: the setup promotion must be readable, got {described} {described_body:?}",
                case.label
            );
        }

        // Repeating the demotion must answer the same thing every time: the first call
        // removes any record, the later ones have nothing left to remove.
        for attempt in 1..=3 {
            let (status, body) = demote(&emulator, &app_instance_arn, &admin_arn).await;
            assert_eq!(
                status, case.expected_status,
                "case {:?}: attempt {attempt} of DeleteAppInstanceAdmin must answer {}, got {status} {body:?}",
                case.label, case.expected_status
            );
            match case.expected_code {
                Some(code) => {
                    assert_eq!(
                        body["Code"].as_str(),
                        Some(code),
                        "case {:?}: attempt {attempt} carried the wrong refusal Code, body {body:?}",
                        case.label
                    );
                    // The refusal names what the REQUEST asked for, so the message is
                    // derived from the input rather than carried as a literal.
                    let message = body["Message"].as_str().unwrap_or_default();
                    assert!(
                        message.contains(&app_instance_arn),
                        "case {:?}: attempt {attempt} must name the requested AppInstance ARN {app_instance_arn}, got {message:?}",
                        case.label
                    );
                }
                None => assert_eq!(
                    body,
                    Value::Null,
                    "case {:?}: attempt {attempt} must answer an empty body, got {body:?}",
                    case.label
                ),
            }
        }

        if case.expected_code.is_none() {
            // The promotion is gone, so the reader no longer finds one: a grant this
            // service holds no record of is refused as a request the caller may not make.
            let (described, described_body) =
                describe_admin(&emulator, &app_instance_arn, &admin_arn).await;
            assert_eq!(
                described, 403,
                "case {:?}: a demoted identity must not be readable as an admin, got {described} {described_body:?}",
                case.label
            );
            assert_eq!(
                (
                    described_body["Code"].as_str(),
                    described_body["Message"].as_str()
                ),
                (Some("Forbidden"), Some(FORBIDDEN_MESSAGE)),
                "case {:?}: wrong refusal reading a demoted admin, body {described_body:?}",
                case.label
            );
        }

        // Demotion does not delete the identity: the stored user is still there.
        let (user_status, user_body) = describe_user(&emulator, &alice).await;
        assert_eq!(
            user_status, 200,
            "case {:?}: the demoted identity must survive, got {user_status} {user_body:?}",
            case.label
        );
        assert_eq!(
            user_body["AppInstanceUser"]["AppInstanceUserArn"].as_str(),
            Some(alice.as_str()),
            "case {:?}: wrong user read back after the demotion, body {user_body:?}",
            case.label
        );

        // And it drops ONLY the promotion it names: the bystander still administers.
        let (bystander, bystander_body) = describe_admin(&emulator, &instance, &bob).await;
        assert_eq!(
            bystander, 200,
            "case {:?}: the bystander admin must still be readable, got {bystander} {bystander_body:?}",
            case.label
        );

        // The listing of the app instance's administrators agrees with both reads: the
        // bystander is in it, the demoted identity is not.
        let listed = listed_admins(&emulator, &instance).await;
        assert!(
            listed.contains(&bob),
            "case {:?}: the bystander admin must still be listed, got {listed:?}",
            case.label
        );
        if case.expected_code.is_none() {
            assert!(
                !listed.contains(&admin_arn),
                "case {:?}: a demoted identity must not be listed, got {listed:?}",
                case.label
            );
        }
    }

    // A demoted identity can be promoted again, which is what makes the demotion a
    // removal from a set rather than a tombstone.
    let (again, again_body) = promote(&emulator, &instance, &alice).await;
    assert_eq!(
        again, 201,
        "re-promoting a demoted identity must answer 201, got {again} {again_body:?}"
    );
    let (described, described_body) = describe_admin(&emulator, &instance, &alice).await;
    assert_eq!(
        described, 200,
        "a re-promoted identity must be readable again, got {described} {described_body:?}"
    );
    let listed = listed_admins(&emulator, &instance).await;
    assert!(
        listed.contains(&alice),
        "a re-promoted identity must be listed again, got {listed:?}"
    );

    // An ARN whose app instance has been DELETED is a different absence from one that
    // never named an app instance: the instance that scoped the promotion is gone, so the
    // request is one this caller may no longer make, as every sibling operation answers.
    let (deleted, delete_body) = emulator
        .call(
            "DELETE",
            &format!("/app-instances/{}", uri_encode(&instance)),
            None,
        )
        .await;
    assert_eq!(
        deleted, 204,
        "DeleteAppInstance must answer 204, got {deleted} {delete_body:?}"
    );
    let (refused, refused_body) = demote(&emulator, &instance, &alice).await;
    assert_eq!(
        refused, 403,
        "demoting under a deleted app instance must answer 403, got {refused} {refused_body:?}"
    );
    assert_eq!(
        refused_body["Code"].as_str(),
        Some("Forbidden"),
        "wrong Code demoting under a deleted app instance, body {refused_body:?}"
    );
    assert_eq!(
        refused_body["Message"].as_str(),
        Some(FORBIDDEN_MESSAGE),
        "wrong Message demoting under a deleted app instance, body {refused_body:?}"
    );
}

/// Which identity kind a row promotes and then deletes. Both kinds are identities of an
/// app instance and both may be promoted (`CreateAppInstanceAdmin`), so both must take
/// their promotion with them.
#[derive(Debug, Clone, Copy)]
enum IdentityKind {
    User,
    Bot,
}

impl IdentityKind {
    /// The collection route the kind's own resource hangs off, as the model binds it:
    /// `/app-instance-users/{AppInstanceUserArn}` and
    /// `/app-instance-bots/{AppInstanceBotArn}`.
    fn collection(self) -> &'static str {
        match self {
            IdentityKind::User => "/app-instance-users",
            IdentityKind::Bot => "/app-instance-bots",
        }
    }
}

/// Mint an identity of `instance` of this kind and answer its ARN.
async fn mint_identity(
    emulator: &Emulator,
    instance: &str,
    kind: IdentityKind,
    id: &str,
) -> String {
    match kind {
        IdentityKind::User => emulator.user(instance, id, &format!("{id}-token")).await,
        IdentityKind::Bot => bot(emulator, instance, &format!("{id}-token"), id).await,
    }
}

/// The identity's own `DELETE`, addressed by ARN.
async fn delete_identity(emulator: &Emulator, kind: IdentityKind, arn: &str) -> (u16, Value) {
    emulator
        .call(
            "DELETE",
            &format!("{}/{}", kind.collection(), uri_encode(arn)),
            None,
        )
        .await
}

/// The identity's own `GET`, addressed by ARN.
async fn describe_identity(emulator: &Emulator, kind: IdentityKind, arn: &str) -> (u16, Value) {
    emulator
        .call(
            "GET",
            &format!("{}/{}", kind.collection(), uri_encode(arn)),
            None,
        )
        .await
}

/// RULE: a recorded promotion is a record OF the identity it names, so it cannot outlive
/// it — deleting the identity drops every promotion held for it, leaving the pair
/// unreadable and the ARN unlisted, while every other promotion of the same app instance
/// stands.
#[tokio::test]
async fn deleting_a_promoted_identity_drops_its_promotion() {
    // Rows span the identity kinds that can be promoted at all, each deleted through its
    // own operation: `DeleteAppInstanceUser` and `DeleteAppInstanceBot`.
    let cases = [
        (
            "a promoted AppInstanceUser deleted by DeleteAppInstanceUser",
            IdentityKind::User,
        ),
        (
            "a promoted AppInstanceBot deleted by DeleteAppInstanceBot",
            IdentityKind::Bot,
        ),
    ];

    let emulator = Emulator::new();
    let instance = emulator
        .app_instance("deleted-admins", "deleted-admins-token")
        .await;
    // A bystander administrator no row deletes: deleting one identity must drop only that
    // identity's promotion.
    let bystander = emulator
        .user(&instance, "bystander", "bystander-token")
        .await;
    let (promoted_bystander, bystander_body) = promote(&emulator, &instance, &bystander).await;
    assert_eq!(
        promoted_bystander, 201,
        "promoting the bystander must answer 201, got {promoted_bystander} {bystander_body:?}"
    );

    for (index, (label, kind)) in cases.iter().enumerate() {
        let identity = mint_identity(&emulator, &instance, *kind, &format!("subject{index}")).await;
        let (promoted, promoted_body) = promote(&emulator, &instance, &identity).await;
        assert_eq!(
            promoted, 201,
            "case {label:?}: the setup promotion must answer 201, got {promoted} {promoted_body:?}"
        );
        let (described, described_body) = describe_admin(&emulator, &instance, &identity).await;
        assert_eq!(
            described, 200,
            "case {label:?}: the setup promotion must be readable, got {described} {described_body:?}"
        );
        let listed = listed_admins(&emulator, &instance).await;
        assert!(
            listed.contains(&identity),
            "case {label:?}: the setup promotion must be listed, got {listed:?}"
        );

        let (deleted, deleted_body) = delete_identity(&emulator, *kind, &identity).await;
        assert_eq!(
            deleted, 204,
            "case {label:?}: deleting the identity must answer 204, got {deleted} {deleted_body:?}"
        );

        // The identity is gone, which is what makes its promotion a record of nothing.
        let (read_back, read_body) = describe_identity(&emulator, *kind, &identity).await;
        assert_ne!(
            read_back, 200,
            "case {label:?}: the deleted identity must not be readable, got {read_back} {read_body:?}"
        );

        // So the promotion is gone too: nothing is left in the shared directory for any
        // reader of the role to be served from, here or in the sibling that honours it.
        let recorded = recorded_admins(&emulator, &instance);
        assert!(
            !recorded.contains(&identity),
            "case {label:?}: expected no promotion left for the deleted identity, got {recorded:?}"
        );
        assert!(
            recorded.contains(&bystander),
            "case {label:?}: expected the bystander's promotion kept, got {recorded:?}"
        );
        // And the reader holds no grant for the pair, which is the service's one answer for
        // a grant it does not hold.
        let (after, after_body) = describe_admin(&emulator, &instance, &identity).await;
        assert_eq!(
            (
                after,
                after_body["Code"].as_str(),
                after_body["Message"].as_str()
            ),
            (403, Some("Forbidden"), Some(FORBIDDEN_MESSAGE)),
            "case {label:?}: a deleted identity must not be readable as an admin, got {after} {after_body:?}"
        );
        let listed = listed_admins(&emulator, &instance).await;
        assert!(
            !listed.contains(&identity),
            "case {label:?}: a deleted identity must not be listed as an admin, got {listed:?}"
        );
        assert!(
            listed.contains(&bystander),
            "case {label:?}: the bystander admin must still be listed, got {listed:?}"
        );
        let (bystander_read, bystander_read_body) =
            describe_admin(&emulator, &instance, &bystander).await;
        assert_eq!(
            bystander_read, 200,
            "case {label:?}: the bystander admin must still be readable, got {bystander_read} {bystander_read_body:?}"
        );
    }

    // The record was DROPPED, not hidden behind the identity's absence: an
    // `AppInstanceUser` re-created under the same id answers to the same ARN, and it is
    // not an administrator until it is promoted again.
    let revived = emulator
        .user(&instance, "subject0", "subject0-revival-token")
        .await;
    let (revived_admin, revived_body) = describe_admin(&emulator, &instance, &revived).await;
    assert_eq!(
        revived_admin, 403,
        "a re-created identity must not inherit the deleted one's promotion, got {revived_admin} {revived_body:?}"
    );
    let listed = listed_admins(&emulator, &instance).await;
    assert!(
        !listed.contains(&revived),
        "a re-created identity must not be listed as an admin, got {listed:?}"
    );
}

/// Which delete runs CONCURRENTLY with the `CreateAppInstanceAdmin` promoting the identity
/// that delete removes — the two deletes whose completion is what the promotion's own
/// existence checks refuse on.
#[derive(Debug, Clone, Copy)]
enum RacingDelete {
    /// `DeleteAppInstanceUser` of the identity being promoted.
    ThePromotedIdentity,
    /// `DeleteAppInstance` of the app instance scoping the promotion.
    TheScopingAppInstance,
}

impl RacingDelete {
    /// Run this delete and answer its `(status, body)`.
    async fn run(self, emulator: &Emulator, instance: &str, identity: &str) -> (u16, Value) {
        match self {
            RacingDelete::ThePromotedIdentity => {
                delete_identity(emulator, IdentityKind::User, identity).await
            }
            RacingDelete::TheScopingAppInstance => delete_app_instance(emulator, instance).await,
        }
    }
}

/// RULE: the existence a promotion is refused on and the record it writes to the shared
/// directory come from ONE snapshot of this service's store, so a delete of either side of
/// a promotion is ordered either entirely BEFORE it — and the promotion is then refused
/// exactly as a promotion naming the resource that delete removed is refused — or entirely
/// AFTER it — and the delete then takes the promotion with it. Either way the directory the
/// role is read from, here and in the sibling that honours it, holds no promotion of an
/// identity or an app instance this service no longer has.
///
/// The rows span what the rule generalises over: which delete races the promotion (the
/// promoted identity's own, the scoping app instance's), and whether the racing promotion is
/// the identity's first or a repeat of one already recorded — over a run of rounds, so
/// either order is reached.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_racing_a_promotion_leaves_no_promotion_of_the_deleted_resource() {
    for racing in [
        RacingDelete::ThePromotedIdentity,
        RacingDelete::TheScopingAppInstance,
    ] {
        for already_promoted in [false, true] {
            let emulator = Arc::new(Emulator::new());
            for round in 0..CONCURRENT_ROUNDS {
                let case =
                    format!("{racing:?}, already promoted: {already_promoted}, round {round}");
                let token = format!("promote-race-{racing:?}-{already_promoted}-{round}");
                let instance = emulator
                    .app_instance(&format!("promote-race-{round}"), &token)
                    .await;
                let subject = emulator
                    .user(&instance, "subject", &format!("{token}-subject"))
                    .await;
                if already_promoted {
                    let (status, body) = promote(&emulator, &instance, &subject).await;
                    assert_eq!(
                        status, 201,
                        "case {case:?}: the setup promotion must answer 201, got {status} {body:?}"
                    );
                }

                let deleter = {
                    let emulator = Arc::clone(&emulator);
                    let instance = instance.clone();
                    let subject = subject.clone();
                    tokio::spawn(async move { racing.run(&emulator, &instance, &subject).await })
                };
                let promoter = {
                    let emulator = Arc::clone(&emulator);
                    let instance = instance.clone();
                    let subject = subject.clone();
                    tokio::spawn(async move { promote(&emulator, &instance, &subject).await })
                };

                let (delete_status, delete_body) = deleter.await.expect("the delete task finished");
                let (promote_status, promote_body) =
                    promoter.await.expect("the promotion task finished");
                assert_eq!(
                    delete_status, 204,
                    "case {case:?}: the delete must answer 204, got {delete_status} \
                     {delete_body:?}"
                );

                // Either order is allowed. Ordered after the delete, the promotion earns the
                // refusal every call naming that deleted resource earns: an identity its app
                // instance no longer holds is absent, while an app instance that was deleted
                // is a request the caller may no longer make.
                let absent_identity = format!("AppInstanceUser {subject} does not exist");
                let refusal: (u16, Option<&str>, Option<&str>) = match racing {
                    RacingDelete::ThePromotedIdentity => {
                        (400, Some("NotFound"), Some(absent_identity.as_str()))
                    }
                    RacingDelete::TheScopingAppInstance => {
                        (403, Some("Forbidden"), Some(FORBIDDEN_MESSAGE))
                    }
                };
                let answered = (
                    promote_status,
                    promote_body["Code"].as_str(),
                    promote_body["Message"].as_str(),
                );
                assert!(
                    promote_status == 201 || answered == refusal,
                    "case {case:?}: expected the promotion to answer either 201 or \
                     {refusal:?}, got {promote_status} {promote_body:?}"
                );

                // And whichever order the two ran in, the delete has the last word: the
                // shared directory holds no promotion of the resource it removed, so no
                // reader of the role — this service's or the sibling's — can be served one.
                let left_behind = recorded_admins(&emulator, &instance);
                assert!(
                    !left_behind.contains(&subject),
                    "case {case:?}: expected no promotion left for the deleted resource, got \
                     {left_behind:?} (the promotion answered {promote_status} {promote_body:?})"
                );
                let (described, described_body) =
                    describe_admin(&emulator, &instance, &subject).await;
                assert_eq!(
                    (
                        described,
                        described_body["Code"].as_str(),
                        described_body["Message"].as_str()
                    ),
                    (403, Some("Forbidden"), Some(FORBIDDEN_MESSAGE)),
                    "case {case:?}: reading the promotion after the delete must be refused, \
                     got {described} {described_body:?}"
                );
                // The app instance survives the row that deletes only the identity, so its
                // listing is served and must report no administrator at all.
                if matches!(racing, RacingDelete::ThePromotedIdentity) {
                    let listed = listed_admins(&emulator, &instance).await;
                    assert!(
                        listed.is_empty(),
                        "case {case:?}: expected the deleted identity unlisted, got {listed:?}"
                    );
                }
            }
        }
    }
}

/// Create and immediately delete `count` further app instances, so that many deletions are
/// recorded AFTER the one a row is about.
///
/// The store remembers at most [`MAX_DELETED_APP_INSTANCES`] deletions and forgets the
/// oldest first, so this is how a test reaches the state in which the deletion under test is
/// no longer remembered at all.
async fn delete_further_app_instances(emulator: &Emulator, label: &str, count: usize) {
    for n in 0..count {
        let arn = emulator
            .app_instance(
                &format!("filler-{label}-{n}"),
                &format!("filler-token-{label}-{n}"),
            )
            .await;
        let (status, body) = delete_app_instance(emulator, &arn).await;
        assert_eq!(
            status, 204,
            "case {label:?}: deleting the {n}th further app instance must answer 204, got \
             {status} {body:?}"
        );
    }
}

/// One row of the stale-promotion table: how many further app-instance deletions separate a
/// read of a promotion from the delete that was supposed to drop it.
#[derive(Debug)]
struct StalePromotionCase {
    /// Doubles as the prefix of every name and token the row mints, so the rows do not
    /// collide.
    label: &'static str,
    further_deletions: usize,
    /// What an instance-keyed read of the deleted app instance answers once those deletions
    /// have happened: the forbidden refusal while the store still remembers the deletion,
    /// and the unknown-ARN refusal once it has forgotten it.
    expected_instance_refusal: (u16, &'static str),
}

/// RULE: `DeleteAppInstance` drops every promotion recorded over the instance it deletes, so
/// the record itself is gone and no later read is served from one — whatever else the store
/// has forgotten by then, and however many app instances were deleted in between.
///
/// The rows span what the rule generalises over: how long the read is separated from the
/// delete by, measured in further deletions (none, one, and as many as the store remembers,
/// which is the point where the deleted ARN reads as an unknown one again and the refusal can
/// no longer come from the store's memory of the deletion), with both promotable identity
/// kinds promoted in every row and a live app instance beside them whose own promotion must
/// survive each row.
#[tokio::test]
async fn no_read_is_served_from_a_promotion_a_deleted_app_instance_left_behind() {
    let cases = [
        StalePromotionCase {
            label: "read-straight-after",
            further_deletions: 0,
            expected_instance_refusal: (403, "Forbidden"),
        },
        StalePromotionCase {
            label: "read-after-one-more-delete",
            further_deletions: 1,
            expected_instance_refusal: (403, "Forbidden"),
        },
        StalePromotionCase {
            label: "read-after-the-deletion-is-forgotten",
            further_deletions: MAX_DELETED_APP_INSTANCES,
            expected_instance_refusal: (400, "NotFound"),
        },
    ];

    for case in &cases {
        // One emulator per row: how many deletions the store remembers is state of the
        // store, so a row that fills that memory must not carry it into the next.
        let emulator = Emulator::new();
        let instance = emulator
            .app_instance(case.label, &format!("{}-token", case.label))
            .await;
        // The bystander: a LIVE app instance with an administrator of its own, which no
        // delete in this row may reach.
        let bystander = emulator
            .app_instance(
                &format!("{}-bystander", case.label),
                &format!("{}-bystander-token", case.label),
            )
            .await;
        let bystander_admin = mint_identity(
            &emulator,
            &bystander,
            IdentityKind::User,
            &format!("{}-bystander-admin", case.label),
        )
        .await;
        let (promoted, promoted_body) = promote(&emulator, &bystander, &bystander_admin).await;
        assert_eq!(
            promoted, 201,
            "case {:?}: promoting the bystander's administrator must answer 201, got \
             {promoted} {promoted_body:?}",
            case.label
        );

        // Both identity kinds an app instance can promote, promoted over the instance the
        // row deletes.
        let mut admins: Vec<String> = Vec::new();
        for (kind, id) in [
            (IdentityKind::User, format!("{}-user", case.label)),
            (IdentityKind::Bot, format!("{}-bot", case.label)),
        ] {
            let admin = mint_identity(&emulator, &instance, kind, &id).await;
            let (promoted, promoted_body) = promote(&emulator, &instance, &admin).await;
            assert_eq!(
                promoted, 201,
                "case {:?}: promoting {admin} must answer 201, got {promoted} {promoted_body:?}",
                case.label
            );
            admins.push(admin);
        }

        let (deleted, deleted_body) = delete_app_instance(&emulator, &instance).await;
        assert_eq!(
            deleted, 204,
            "case {:?}: DeleteAppInstance must answer 204, got {deleted} {deleted_body:?}",
            case.label
        );
        delete_further_app_instances(&emulator, case.label, case.further_deletions).await;

        // Which regime the row is in: whether the store still remembers this deletion is
        // exactly what the row varies, and this read is what pins it — the last row's
        // refusals below cannot be coming from a remembered deletion.
        let (instance_read, instance_body) = emulator
            .call(
                "GET",
                &format!("/app-instances/{}", uri_encode(&instance)),
                None,
            )
            .await;
        assert_eq!(
            (instance_read, instance_body["Code"].as_str()),
            (
                case.expected_instance_refusal.0,
                Some(case.expected_instance_refusal.1)
            ),
            "case {:?}: expected DescribeAppInstance of the deleted instance to answer {:?}, \
             got {instance_read} {instance_body:?}",
            case.label,
            case.expected_instance_refusal
        );

        // The promotions went with the instance that granted them, so there is no record
        // for any reader of the role — this service's or the sibling's — to be served from.
        let left_behind = recorded_admins(&emulator, &instance);
        assert!(
            left_behind.is_empty(),
            "case {:?}: expected no promotion left over the deleted app instance, got \
             {left_behind:?}",
            case.label
        );
        for admin in &admins {
            let (described, described_body) = describe_admin(&emulator, &instance, admin).await;
            assert_eq!(
                (
                    described,
                    described_body["Code"].as_str(),
                    described_body["Message"].as_str()
                ),
                (403, Some("Forbidden"), Some(FORBIDDEN_MESSAGE)),
                "case {:?}: reading the promotion of {admin} must be refused, got {described} \
                 {described_body:?}",
                case.label
            );
        }
        let (listed, listed_body) = list_admins(&emulator, &instance).await;
        assert_eq!(
            (listed, listed_body["Code"].as_str()),
            (
                case.expected_instance_refusal.0,
                Some(case.expected_instance_refusal.1)
            ),
            "case {:?}: expected listing the deleted instance's administrators to answer \
             {:?}, got {listed} {listed_body:?}",
            case.label,
            case.expected_instance_refusal
        );

        // And the bystander's promotion is untouched by the delete and by every further
        // deletion the row made.
        assert_eq!(
            recorded_admins(&emulator, &bystander),
            vec![bystander_admin.clone()],
            "case {:?}: expected the bystander's promotion kept, got {:?}",
            case.label,
            recorded_admins(&emulator, &bystander)
        );
        let (bystander_read, bystander_read_body) =
            describe_admin(&emulator, &bystander, &bystander_admin).await;
        assert_eq!(
            bystander_read, 200,
            "case {:?}: the bystander's administrator must still be readable, got \
             {bystander_read} {bystander_read_body:?}",
            case.label
        );
    }
}
