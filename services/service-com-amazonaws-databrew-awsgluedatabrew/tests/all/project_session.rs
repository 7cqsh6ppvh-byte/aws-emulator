// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `StartProjectSession`: the interactive session it opens on a
//! project, the id it hands the client, the status that session reports as the clock
//! advances it, and the two refusals — a project that does not exist, and a project
//! another client is already working on.
//!
//! Every case drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request), so what is asserted is the HTTP status, the error code and the JSON body a
//! client sees.
//!
//! The tables below span the classes the implementation generalises over rather than one
//! recorded request: every form a project name takes and every shape a project can be in
//! when a session is opened on it, both ways a request can decline to take control
//! (`AssumeControl` absent and explicitly false), and every way the project a start
//! names can fail to resolve.

use std::time::Duration;

use serde_json::{json, Value};

use crate::databrew_harness::{
    create_project, describe_project, label, seed_dataset_and_recipe, Emulator, Reply,
    CALLER_PRINCIPAL, ROLE_ARN,
};

/// `StartProjectSession`: `PUT /projects/{Name}/startProjectSession` (model:
/// `smithy_query(query="operation", operation="StartProjectSession")`). `Name` is an
/// `@httpLabel`, so it travels in the URI and the body carries `AssumeControl` alone —
/// which a row leaves out entirely when `assume_control` is `None`.
async fn start_project_session(
    emulator: &Emulator,
    name: &str,
    assume_control: Option<bool>,
) -> Reply {
    let body = match assume_control {
        Some(assume_control) => json!({"AssumeControl": assume_control}),
        None => json!({}),
    };
    emulator
        .call(
            "PUT",
            &format!("/projects/{}/startProjectSession", label(name)),
            Some(body),
        )
        .await
}

/// `DeleteProject`: `DELETE /projects/{Name}`.
async fn delete_project(emulator: &Emulator, name: &str) -> Reply {
    emulator
        .call("DELETE", &format!("/projects/{}", label(name)), None)
        .await
}

/// Whether `value` is a well-formed `ClientSessionId`: `len 1..255` and
/// `^[a-zA-Z0-9][a-zA-Z0-9-]*$` (model: `smithy_query(query="operation",
/// operation="StartProjectSession")` reports both on the output member), checked
/// character by character rather than against a copy of the id the handler minted.
fn is_a_client_session_id(value: &str) -> bool {
    let within_length = (1..=255).contains(&value.chars().count());
    let first_is_alphanumeric = value.chars().next().is_some_and(char::is_alphanumeric);
    let rest_is_the_character_set = value
        .chars()
        .skip(1)
        .all(|character| character.is_alphanumeric() || character == '-');
    within_length && first_is_alphanumeric && rest_is_the_character_set
}

/// Create one project of `name` against a dataset and a recipe of its own, carrying the
/// `Sample` and `Tags` the row asks for, so each row's project is a different shape.
async fn given_project(
    emulator: &Emulator,
    name: &str,
    suffix: &str,
    sample: Option<Value>,
    tags: Option<Value>,
) {
    let (dataset, recipe) = seed_dataset_and_recipe(emulator, suffix).await;
    let mut body = json!({
        "Name": name,
        "DatasetName": dataset,
        "RecipeName": recipe,
        "RoleArn": ROLE_ARN,
    });
    if let Some(sample) = sample {
        body["Sample"] = sample;
    }
    if let Some(tags) = tags {
        body["Tags"] = tags;
    }
    let created = create_project(emulator, body).await;
    assert_eq!(
        created.status, 200,
        "the project {name:?} a session is opened on must be created, got {} {:?}",
        created.status, created.body
    );
}

/// One row of the open table: the project a session is opened on, the shape of its
/// definition and whether the start asked to take control.
struct OpenCase {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The project's name, which is also the label the start travels under.
    name: &'static str,
    /// The `AssumeControl` the start carries, left out of the body entirely when `None`.
    assume_control: Option<bool>,
    /// The `Sample` the project is created with, if any.
    sample: Option<Value>,
    /// The `Tags` the project is created with, if any.
    tags: Option<Value>,
}

/// A session opened on a project is reported by a later read of that project: the start
/// answers the project's name and a system-generated `ClientSessionId`, and
/// `DescribeProject` reports the session's status, who opened it and when — none of which
/// the project reported before.
///
/// The rows differ along the form of the project's name, the shape of its definition and
/// whether the start asked to take control of a session nothing holds; the session that
/// comes out of each one is the same.
#[tokio::test]
async fn opening_a_session_is_reported_by_a_later_read_of_the_project() {
    let cases = [
        OpenCase {
            case: "a plain name, no Sample, no Tags",
            name: "plain",
            assume_control: None,
            sample: None,
            tags: None,
        },
        OpenCase {
            case: "a hyphenated name and a Sample",
            name: "with-hyphen",
            assume_control: None,
            sample: Some(json!({"Size": 1, "Type": "LAST_N"})),
            tags: None,
        },
        OpenCase {
            case: "a name with a space and Tags",
            name: "with space",
            assume_control: Some(false),
            sample: None,
            tags: Some(json!({"team": "data"})),
        },
        OpenCase {
            case: "a name with a period, asking to take control of a session nothing holds",
            name: "with.period",
            assume_control: Some(true),
            sample: Some(json!({"Size": 5000, "Type": "RANDOM"})),
            tags: Some(json!({"team": "data", "env": "test"})),
        },
        OpenCase {
            case: "a mixed-case name",
            name: "MiXeD123",
            assume_control: Some(false),
            sample: Some(json!({"Type": "FIRST_N"})),
            tags: None,
        },
    ];

    let emulator = Emulator::new();
    let mut session_ids: Vec<String> = Vec::new();
    for (index, row) in cases.into_iter().enumerate() {
        let OpenCase {
            case,
            name,
            assume_control,
            sample,
            tags,
        } = row;
        given_project(&emulator, name, &index.to_string(), sample, tags).await;

        let before = describe_project(&emulator, name).await;
        for member in ["SessionStatus", "OpenedBy", "OpenDate"] {
            assert!(
                before.is_absent(member),
                "case {case:?}: a project with no session must report no {member}, got {:?}",
                before.body[member]
            );
        }

        let started = start_project_session(&emulator, name, assume_control).await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: expected StartProjectSession to answer 200, got {} {:?}",
            started.status, started.body
        );
        assert_eq!(
            started.text("Name"),
            name,
            "case {case:?}: the start must name the project it opened, got {:?}",
            started.body
        );
        let session_id = started.text("ClientSessionId");
        assert!(
            is_a_client_session_id(&session_id),
            "case {case:?}: expected a well-formed ClientSessionId, got {session_id:?}"
        );
        assert!(
            !session_ids.contains(&session_id),
            "case {case:?}: every session must get an id of its own, got {session_id:?} again"
        );
        session_ids.push(session_id);

        let described = describe_project(&emulator, name).await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: expected DescribeProject to answer 200, got {} {:?}",
            described.status, described.body
        );
        // "PROVISIONING - allocating resources for the session" (model:
        // `DescribeProjectResponse$SessionStatus`): the session is reported as being
        // allocated, which is what a client reading it straight after the start sees.
        assert_eq!(
            described.text("SessionStatus"),
            "PROVISIONING",
            "case {case:?}: unexpected SessionStatus, got {:?}",
            described.body["SessionStatus"]
        );
        assert_eq!(
            described.text("OpenedBy"),
            CALLER_PRINCIPAL,
            "case {case:?}: expected OpenedBy to name the calling principal, got {:?}",
            described.body["OpenedBy"]
        );
        let open_date = described.body["OpenDate"].as_f64().unwrap_or_default();
        let create_date = described.body["CreateDate"].as_f64().unwrap_or_default();
        assert!(
            open_date >= create_date && create_date > 0.0,
            "case {case:?}: expected an OpenDate at or after the project's CreateDate, got \
             {open_date} and {create_date}"
        );
        // Opening a session is not a change to the project's DEFINITION, so the project
        // still reports no modification and still reads back what it was created with.
        for member in ["LastModifiedDate", "LastModifiedBy"] {
            assert!(
                described.is_absent(member),
                "case {case:?}: opening a session must not report a modification, got {:?} for \
                 {member}",
                described.body[member]
            );
        }
        assert_eq!(
            described.member("Sample"),
            before.member("Sample"),
            "case {case:?}: opening a session must leave the project's Sample alone"
        );
        assert_eq!(
            described.member("Tags"),
            before.member("Tags"),
            "case {case:?}: opening a session must leave the project's Tags alone"
        );
    }
}

/// A project is worked on in ONE session: a start that does not ask to take control is
/// refused for as long as the project holds a session, and leaves that session as it was;
/// a start that asks to take control replaces it with a session of its own.
///
/// The rows differ along the two ways a request declines to take control — the member
/// left out, and the member sent as `false` — which the model's wire default makes the
/// same request.
#[tokio::test]
async fn a_held_session_is_refused_without_assume_control_and_replaced_with_it() {
    let emulator = Emulator::new();
    let name = "held-project";
    given_project(&emulator, name, "held", None, None).await;

    let first = start_project_session(&emulator, name, None).await;
    assert_eq!(
        first.status, 200,
        "the first session must open, got {} {:?}",
        first.status, first.body
    );
    let held_session_id = first.text("ClientSessionId");
    let held = describe_project(&emulator, name).await;

    for (case, assume_control) in [
        ("AssumeControl left out", None),
        ("AssumeControl sent as false", Some(false)),
    ] {
        let refused = start_project_session(&emulator, name, assume_control).await;
        assert_eq!(
            refused.status, 409,
            "case {case:?}: expected 409, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some("ConflictException"),
            "case {case:?}: expected ConflictException, got {:?}",
            refused.error_type
        );
        assert_eq!(
            refused.error_message(),
            format!("The project {name} is already in use by {CALLER_PRINCIPAL}."),
            "case {case:?}: unexpected message, got {:?}",
            refused.body
        );
        assert!(
            refused.is_absent("ClientSessionId"),
            "case {case:?}: a refused start must hand out no session id, got {:?}",
            refused.body["ClientSessionId"]
        );

        // The refusal changed nothing: the session the first start opened is still the
        // project's, opened by the same principal at the same instant.
        let after = describe_project(&emulator, name).await;
        for member in ["SessionStatus", "OpenedBy", "OpenDate"] {
            assert_eq!(
                after.member(member),
                held.member(member),
                "case {case:?}: the refused start must leave {member} as the held session had it"
            );
        }
    }

    // Taking control replaces the session: a session id of its own, and the project
    // reports a session opened no earlier than the one it replaced.
    let taken = start_project_session(&emulator, name, Some(true)).await;
    assert_eq!(
        taken.status, 200,
        "case \"AssumeControl sent as true\": expected 200, got {} {:?}",
        taken.status, taken.body
    );
    let taken_session_id = taken.text("ClientSessionId");
    assert!(
        is_a_client_session_id(&taken_session_id),
        "case \"AssumeControl sent as true\": expected a well-formed ClientSessionId, got \
         {taken_session_id:?}"
    );
    assert_ne!(
        taken_session_id, held_session_id,
        "case \"AssumeControl sent as true\": taking control must mint a session of its own"
    );
    let after_takeover = describe_project(&emulator, name).await;
    assert!(
        after_takeover.body["OpenDate"].as_f64().unwrap_or_default()
            >= held.body["OpenDate"].as_f64().unwrap_or_default(),
        "case \"AssumeControl sent as true\": expected an OpenDate no earlier than the replaced \
         session's, got {:?} after {:?}",
        after_takeover.body["OpenDate"],
        held.body["OpenDate"]
    );
    // And the project it took over is held again, so the next start without
    // `AssumeControl` is refused exactly as before.
    assert_eq!(
        start_project_session(&emulator, name, Some(false)).await.status,
        409,
        "case \"a session taken over\": the replacing session must hold the project too"
    );
}

/// A session is opened ON a project, so a start whose `Name` resolves to no project is
/// refused with the modelled `ResourceNotFoundException` in the sentence THIS site words a
/// missing project with — the project sentence without its terminating period, where a
/// project READ ends in one — and stores nothing, whether or not it asked to take control.
///
/// The rows differ along the way the name fails to resolve: never created, removed by a
/// delete, removed while it held a session, and a name that belongs to a resource of
/// another kind.
#[tokio::test]
async fn a_session_cannot_be_opened_on_a_project_that_does_not_resolve() {
    let emulator = Emulator::new();

    // A project that was deleted, and one that was deleted while a session was open on
    // it: the record is gone in both, which is the only thing the start reads.
    given_project(&emulator, "deleted-project", "deleted", None, None).await;
    assert_eq!(
        delete_project(&emulator, "deleted-project").await.status,
        200,
        "the project the delete removes must be deleted"
    );
    given_project(&emulator, "deleted-open-project", "deleted-open", None, None).await;
    assert_eq!(
        start_project_session(&emulator, "deleted-open-project", None)
            .await
            .status,
        200,
        "the session on the project the delete removes must open first"
    );
    assert_eq!(
        delete_project(&emulator, "deleted-open-project").await.status,
        200,
        "a project with an open session must still delete"
    );
    // A dataset and a recipe exist under these names; neither is a project.
    let (dataset, recipe) = seed_dataset_and_recipe(&emulator, "other-kinds").await;

    let cases = [
        ("a project nobody created", "ghost".to_string()),
        ("a project a delete removed", "deleted-project".to_string()),
        (
            "a project a delete removed while a session was open on it",
            "deleted-open-project".to_string(),
        ),
        ("a dataset's name", dataset),
        ("a recipe's name", recipe),
    ];

    for (case, name) in cases {
        for assume_control in [None, Some(false), Some(true)] {
            let refused = start_project_session(&emulator, &name, assume_control).await;
            assert_eq!(
                refused.status, 404,
                "case {case:?} (AssumeControl {assume_control:?}): expected 404, got {} {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_type.as_deref(),
                Some("ResourceNotFoundException"),
                "case {case:?} (AssumeControl {assume_control:?}): expected \
                 ResourceNotFoundException, got {:?}",
                refused.error_type
            );
            assert_eq!(
                refused.error_message(),
                format!("The project {name} wasn't found"),
                "case {case:?} (AssumeControl {assume_control:?}): unexpected message, got {:?}",
                refused.body
            );
            assert_eq!(
                describe_project(&emulator, &name).await.status,
                404,
                "case {case:?} (AssumeControl {assume_control:?}): the refused start must store \
                 no project"
            );
        }

        // The READ of the same missing project states the project sentence WITH its
        // terminating period, so the two sites keep wording this miss differently.
        assert_eq!(
            describe_project(&emulator, &name).await.error_message(),
            format!("The project {name} wasn't found."),
            "case {case:?}: a project read must keep its own not-found sentence"
        );
    }
}

/// A session is allocated before it can be used, so it is reported `PROVISIONING` and
/// reaches `ASSIGNED` on the clock — "the session is ready for use" (model:
/// `DescribeProjectResponse$SessionStatus`) — with nobody asking for the transition.
/// Reading the project is what reports it, and reporting it changes nothing else about
/// the session.
#[tokio::test]
async fn an_opened_session_reaches_assigned_on_the_clock() {
    let emulator = Emulator::new();
    let name = "provisioning-project";
    given_project(&emulator, name, "provisioning", None, None).await;

    assert_eq!(
        start_project_session(&emulator, name, None).await.status,
        200,
        "the session whose status advances must open"
    );
    let provisioning = describe_project(&emulator, name).await;
    assert_eq!(
        provisioning.text("SessionStatus"),
        "PROVISIONING",
        "case \"straight after the start\": unexpected SessionStatus, got {:?}",
        provisioning.body["SessionStatus"]
    );

    // The condition is what is waited for, over a deadline far larger than the
    // transition's own span; nothing here asserts on elapsed time, and nothing on the
    // request path sleeps.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let assigned = loop {
        let described = describe_project(&emulator, name).await;
        if described.text("SessionStatus") == "ASSIGNED" {
            break described;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case \"after the transition falls due\": the session must reach ASSIGNED, last seen \
             {:?}",
            described.body["SessionStatus"]
        );
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(50));
    };

    // The clock advanced the STATUS and nothing else: the session is still the one that
    // was opened, by the same principal at the same instant.
    for member in ["OpenedBy", "OpenDate"] {
        assert_eq!(
            assigned.member(member),
            provisioning.member(member),
            "case \"after the transition falls due\": the transition must leave {member} alone"
        );
    }
    // And the read is reporting, not advancing: a second read answers the same session.
    let read_again = describe_project(&emulator, name).await;
    for member in ["SessionStatus", "OpenedBy", "OpenDate"] {
        assert_eq!(
            read_again.member(member),
            assigned.member(member),
            "case \"read twice\": a read must not change what the next one sees for {member}"
        );
    }
}
