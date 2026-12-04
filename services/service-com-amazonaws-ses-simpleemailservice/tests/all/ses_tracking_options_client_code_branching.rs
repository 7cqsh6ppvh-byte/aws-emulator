// SPDX-License-Identifier: CC0-1.0

//! Managing a configuration set's tracking options from the `Error.Code` alone,
//! end to end over the awsQuery wire.
//!
//! The rule this suite pins: a refused tracking-options request is answered under
//! the error name Amazon SES publishes for that refusal class — the error shape's
//! name with the trailing `Exception` dropped, as every refusal of this surface is
//! coded — so a client that reads nothing but `Error.Code` can run the two control
//! flows the published names are there for: create-or-update ("the set is already
//! configured, switch to the update") and delete-if-present ("the set carries
//! none, there is nothing to remove"). The code a client branches on is never the
//! Smithy shape name, and the two classes stay distinguishable from each other and
//! from a set the account does not hold.
//!
//! Every row therefore goes through the code, not through a status or a sentence:
//! each call's answer is reduced to `Ok` or the code it was refused under before
//! anything is asserted, and a code carrying the Smithy suffix fails the row
//! whatever else matches.
//!
//! The table spans what the rule generalises over: the form of the configuration
//! set name (one character, mixed case with both separators, the longest the
//! documented naming rule admits), the form of the tracking domain (a verified
//! apex, one label under it, several labels, a label of digits and dashes), the
//! apex the domains sit under, whether the second write names a different domain
//! or repeats the stored one, how often each flow is run (so the flow is
//! idempotent rather than working once), and which operation reports the absence
//! (`DeleteConfigurationSetTrackingOptions` and
//! `UpdateConfigurationSetTrackingOptions` report one class between them).

use crate::harness::{
    call, element, emulator_and_engine, error_envelope, field, settle_verifications,
};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The error name `CreateConfigurationSetTrackingOptions`' own API reference
/// publishes for a set that already carries an association, which is what a
/// client's create-or-update branches on.
const ALREADY_EXISTS: &str = "TrackingOptionsAlreadyExists";

/// The error name `Delete`/`UpdateConfigurationSetTrackingOptions` publish for a
/// set carrying no association, which is what a client's delete-if-present
/// branches on.
const DOES_NOT_EXIST: &str = "TrackingOptionsDoesNotExist";

/// The error name every operation of this surface publishes for a configuration
/// set the account does not hold — a DIFFERENT cause, which a client must be able
/// to tell apart from a set that merely carries no association.
const NO_SUCH_SET: &str = "ConfigurationSetDoesNotExist";

/// The sentence the already-configured refusal reports, naming the set it
/// rejected.
fn already_an_association(set: &str) -> String {
    format!("There is already a tracking options for configuration set <{set}>")
}

/// The sentence the no-association refusal reports, naming the set it rejected.
fn no_association(set: &str) -> String {
    format!("There are no tracking options for configuration set <{set}>")
}

/// The sentence a request naming a set the account does not hold is refused with.
fn no_such_set(set: &str) -> String {
    format!("Configuration set <{set}> does not exist.")
}

/// One answer as a CLIENT reads it: the call worked, or it was refused under a
/// code the client can branch on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    /// HTTP 200: the write was taken.
    Ok,
    /// A refusal, as the `Error.Code` and `Error.Message` of the query envelope.
    Refused { code: String, message: String },
}

/// Reduce one response to what a client branches on, checking the shape of the
/// answer itself first: a refusal of this surface is HTTP 400 carrying a code and
/// a sentence, and the code is the published error name rather than the Smithy
/// shape name — a code ending in `Exception` fails the row here, before any
/// particular code is expected.
fn answer(case: &str, status: u16, body: &str) -> Answer {
    if status == 200 {
        return Answer::Ok;
    }
    assert_eq!(
        status, 400,
        "case {case}: expected 200 or a 400 refusal, got {status} with {body}"
    );
    let (code, message) = error_envelope(body);
    let code = code.unwrap_or_else(|| panic!("case {case}: expected an Error.Code in {body}"));
    assert!(
        !code.ends_with("Exception"),
        "case {case}: expected the error name the service publishes, got the Smithy shape name \
         {code:?} in {body}"
    );
    let message = message.unwrap_or_else(|| {
        panic!("case {case}: expected an Error.Message beside the code in {body}")
    });
    Answer::Refused { code, message }
}

/// `VerifyDomainIdentity`, carried through to a VERIFIED domain so a tracking
/// domain under it is one Amazon SES would redirect through: asking only starts
/// the verification, and these rows are about the association rather than about
/// the span the record stays pending for.
async fn verify_domain(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    domain: &str,
) {
    let (status, body) = call(router, "VerifyDomainIdentity", &[field("Domain", domain)]).await;
    assert_eq!(
        status, 200,
        "case verify {domain}: expected 200, got {status} with {body}"
    );
    settle_verifications(engine);
}

/// `CreateConfigurationSet`.
async fn given_configuration_set(router: &MultiServiceRouter, set: &str) {
    let (status, body) = call(
        router,
        "CreateConfigurationSet",
        &[field("ConfigurationSet.Name", set)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case create set {set:?}: expected 200, got {status} with {body}"
    );
}

/// `CreateConfigurationSetTrackingOptions`, as a client reads its answer.
async fn create_tracking_options(
    router: &MultiServiceRouter,
    case: &str,
    set: &str,
    domain: &str,
) -> Answer {
    let (status, body) = call(
        router,
        "CreateConfigurationSetTrackingOptions",
        &[
            field("ConfigurationSetName", set),
            field("TrackingOptions.CustomRedirectDomain", domain),
        ],
    )
    .await;
    answer(case, status, &body)
}

/// `UpdateConfigurationSetTrackingOptions`, as a client reads its answer.
async fn update_tracking_options(
    router: &MultiServiceRouter,
    case: &str,
    set: &str,
    domain: &str,
) -> Answer {
    let (status, body) = call(
        router,
        "UpdateConfigurationSetTrackingOptions",
        &[
            field("ConfigurationSetName", set),
            field("TrackingOptions.CustomRedirectDomain", domain),
        ],
    )
    .await;
    answer(case, status, &body)
}

/// `DeleteConfigurationSetTrackingOptions`, as a client reads its answer.
async fn delete_tracking_options(router: &MultiServiceRouter, case: &str, set: &str) -> Answer {
    let (status, body) = call(
        router,
        "DeleteConfigurationSetTrackingOptions",
        &[field("ConfigurationSetName", set)],
    )
    .await;
    answer(case, status, &body)
}

/// The custom redirect domain `DescribeConfigurationSet` reports for `set`, or
/// `None` when the set carries no tracking options — what each flow is judged to
/// have achieved.
async fn described_tracking_domain(router: &MultiServiceRouter, set: &str) -> Option<String> {
    let (status, body) = call(
        router,
        "DescribeConfigurationSet",
        &[
            field("ConfigurationSetName", set),
            field("ConfigurationSetAttributeNames.member.1", "trackingOptions"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case describe {set:?}: expected 200, got {status} with {body}"
    );
    element(&body, "TrackingOptions")
        .as_deref()
        .and_then(|options| element(options, "CustomRedirectDomain"))
}

/// The create-or-update a client writes against this surface: create, and when
/// the refusal's CODE says the set is already configured, switch to the update.
/// Nothing but the code decides which branch runs.
async fn ensure_tracking_options(
    router: &MultiServiceRouter,
    case: &str,
    set: &str,
    domain: &str,
) -> &'static str {
    match create_tracking_options(router, case, set, domain).await {
        Answer::Ok => "created",
        Answer::Refused { code, message } if code == ALREADY_EXISTS => {
            assert_eq!(
                message,
                already_an_association(set),
                "case {case}: expected the already-configured sentence naming {set:?}, \
                 got {message:?}"
            );
            let answered = update_tracking_options(router, case, set, domain).await;
            assert_eq!(
                answered,
                Answer::Ok,
                "case {case}: expected the update the code sent the client to, got {answered:?}"
            );
            "updated"
        }
        other => panic!(
            "case {case}: expected success or a refusal coded {ALREADY_EXISTS}, got {other:?}"
        ),
    }
}

/// The delete-if-present a client writes against this surface: delete, and treat
/// the CODE that says the set carries no association as "nothing to remove".
async fn delete_tracking_options_if_present(
    router: &MultiServiceRouter,
    case: &str,
    set: &str,
) -> &'static str {
    match delete_tracking_options(router, case, set).await {
        Answer::Ok => "removed",
        Answer::Refused { code, message } if code == DOES_NOT_EXIST => {
            assert_eq!(
                message,
                no_association(set),
                "case {case}: expected the no-association sentence naming {set:?}, got {message:?}"
            );
            "nothing to remove"
        }
        other => panic!(
            "case {case}: expected success or a refusal coded {DOES_NOT_EXIST}, got {other:?}"
        ),
    }
}

/// One row: a configuration set and the two domains the flows store on it.
struct Row {
    /// The `ConfigurationSetName`, in one of the forms the naming rule admits.
    set: String,
    /// The `CustomRedirectDomain` the first write stores.
    first: String,
    /// The domain the SECOND write names — a different one, or the stored one
    /// repeated, which the refusal makes no difference between.
    second: String,
}

/// The rows every flow below is run over.
///
/// `ConfigurationSet$Name`: "Contain only letters (a-z, A-Z), numbers (0-9),
/// underscores (_), or dashes (-)" and "Contain 64 characters or fewer", so the
/// names span one character, both separators with mixed case, and the longest
/// name admitted. The domains span the verified apex itself, one label under it,
/// several labels, and a label carrying digits and dashes, under two different
/// verified apexes.
fn rows() -> Vec<Row> {
    vec![
        Row {
            set: "a".to_string(),
            first: "click.example.com".to_string(),
            second: "track.example.com".to_string(),
        },
        Row {
            set: "Flow_Set-2".to_string(),
            first: "example.net".to_string(),
            second: "deep.nested.example.net".to_string(),
        },
        Row {
            set: "a".repeat(64),
            first: "a-1.example.com".to_string(),
            // The same domain repeated: the collision is about the association,
            // not about the domain the second write names.
            second: "a-1.example.com".to_string(),
        },
        Row {
            set: "9".to_string(),
            first: "deep.nested.click.example.net".to_string(),
            second: "example.com".to_string(),
        },
    ]
}

/// The verified apexes the rows' domains sit under.
const VERIFIED_APEXES: [&str; 2] = ["example.com", "example.net"];

/// An account holding those identities.
async fn account() -> MultiServiceRouter {
    let (router, engine) = emulator_and_engine();
    for apex in VERIFIED_APEXES {
        verify_domain(&router, &engine, apex).await;
    }
    router
}

#[tokio::test]
async fn a_client_branching_on_the_code_alone_runs_create_or_update() {
    let router = account().await;
    for row in rows() {
        let Row { set, first, second } = row;
        given_configuration_set(&router, &set).await;

        // Nothing is configured yet, so the create itself is what stores it.
        let case = format!("create-or-update {set:?} to {first:?}");
        let path = ensure_tracking_options(&router, &case, &set, &first).await;
        assert_eq!(
            path, "created",
            "case {case}: expected the create to store the first association, took the \
             {path:?} branch"
        );
        let reported = described_tracking_domain(&router, &set).await;
        assert_eq!(
            reported.as_deref(),
            Some(first.as_str()),
            "case {case}: expected the stored domain {first:?}, got {reported:?}"
        );

        // Now the set IS configured, so the same flow has to reach the update —
        // and reach it again on every later run, not only the first.
        for round in 1..=2 {
            let case = format!("create-or-update {set:?} to {second:?} round {round}");
            let path = ensure_tracking_options(&router, &case, &set, &second).await;
            assert_eq!(
                path, "updated",
                "case {case}: expected the already-configured code to send the client to the \
                 update, took the {path:?} branch"
            );
            let reported = described_tracking_domain(&router, &set).await;
            assert_eq!(
                reported.as_deref(),
                Some(second.as_str()),
                "case {case}: expected the updated domain {second:?}, got {reported:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_client_branching_on_the_code_alone_runs_delete_if_present() {
    let router = account().await;
    for row in rows() {
        let Row { set, first, .. } = row;
        given_configuration_set(&router, &set).await;

        // A set created without tracking options carries none, so the flow has
        // nothing to remove and says so from the code rather than aborting.
        let case = format!("delete-if-present {set:?} with no association");
        let path = delete_tracking_options_if_present(&router, &case, &set).await;
        assert_eq!(
            path, "nothing to remove",
            "case {case}: expected the no-association code, took the {path:?} branch"
        );

        // The SAME class reaches a client through the other operation that needs
        // an existing association, so one branch covers both.
        let case = format!("update {set:?} with no association");
        let answered = update_tracking_options(&router, &case, &set, &first).await;
        assert_eq!(
            answered,
            Answer::Refused {
                code: DOES_NOT_EXIST.to_string(),
                message: no_association(&set),
            },
            "case {case}: expected the no-association refusal, got {answered:?}"
        );

        // With an association in place the flow removes it, and a re-run finds
        // nothing to remove again.
        let case = format!("delete-if-present {set:?} holding {first:?}");
        let created = create_tracking_options(&router, &case, &set, &first).await;
        assert_eq!(
            created,
            Answer::Ok,
            "case {case}: expected the association to be stored, got {created:?}"
        );
        let path = delete_tracking_options_if_present(&router, &case, &set).await;
        assert_eq!(
            path, "removed",
            "case {case}: expected the association to be removed, took the {path:?} branch"
        );
        let reported = described_tracking_domain(&router, &set).await;
        assert_eq!(
            reported, None,
            "case {case}: expected the set to carry no tracking options, got {reported:?}"
        );
        let case = format!("delete-if-present {set:?} a second time");
        let path = delete_tracking_options_if_present(&router, &case, &set).await;
        assert_eq!(
            path, "nothing to remove",
            "case {case}: expected the no-association code again, took the {path:?} branch"
        );
    }
}

#[tokio::test]
async fn the_two_tracking_options_classes_stay_apart_from_a_set_that_is_absent() {
    let router = account().await;
    // A set the account does not hold is a DIFFERENT cause from a set carrying no
    // association: a client that branches on the code has to see the two coded
    // apart, over every form of name the rule admits.
    for set in ["absent-set".to_string(), "Z".to_string(), "a".repeat(64)] {
        let case = format!("delete {set:?} which was never created");
        let answered = delete_tracking_options(&router, &case, &set).await;
        assert_eq!(
            answered,
            Answer::Refused {
                code: NO_SUCH_SET.to_string(),
                message: no_such_set(&set),
            },
            "case {case}: expected the absent-set refusal, got {answered:?}"
        );
    }

    // And the two tracking-options classes are coded apart from each other on one
    // set: first the absence, then — once configured — the conflict.
    let set = "both-classes";
    given_configuration_set(&router, set).await;
    let case = format!("delete {set:?} with no association");
    let answered = delete_tracking_options(&router, &case, set).await;
    assert_eq!(
        answered,
        Answer::Refused {
            code: DOES_NOT_EXIST.to_string(),
            message: no_association(set),
        },
        "case {case}: expected the no-association refusal, got {answered:?}"
    );
    let case = format!("create a second association on {set:?}");
    let created = create_tracking_options(&router, &case, set, "click.example.com").await;
    assert_eq!(
        created,
        Answer::Ok,
        "case {case}: expected the first association to be stored, got {created:?}"
    );
    let answered = create_tracking_options(&router, &case, set, "track.example.net").await;
    assert_eq!(
        answered,
        Answer::Refused {
            code: ALREADY_EXISTS.to_string(),
            message: already_an_association(set),
        },
        "case {case}: expected the already-configured refusal, got {answered:?}"
    );
    // The refused create changed nothing a later caller reads.
    let reported = described_tracking_domain(&router, set).await;
    assert_eq!(
        reported.as_deref(),
        Some("click.example.com"),
        "case {case}: expected the stored domain to be left alone, got {reported:?}"
    );
}
