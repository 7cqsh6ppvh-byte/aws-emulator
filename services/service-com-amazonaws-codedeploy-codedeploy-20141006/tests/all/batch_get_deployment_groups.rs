// SPDX-License-Identifier: CC0-1.0

//! `BatchGetDeploymentGroups`, driven over the wire.
//!
//! RULE under test: the batch is answered HTTP 200 with one stored record per
//! requested name the named application holds a deployment group under, and
//! every requested name it holds NO group under is reported in the batch-level
//! `errorMessage` — the only signal the call gives of a partial failure, since
//! the model declares no error for an unknown deployment group name
//! (`smithy_query(query="operation",operation="BatchGetDeploymentGroups")`:
//! output `{deploymentGroupsInfo, errorMessage}`, errorMessage "Information
//! about errors that might have occurred during the API call"). A batch every
//! name of which resolved reports no error, as the empty string; a request the
//! call cannot answer at all is refused HTTP 400 with its modelled error
//! instead.
//!
//! The suites are TABLES whose rows differ along what the rule generalises over:
//! which application the batch is asked under, how many names it asks for, how
//! many of them resolve, the order they are named in, whether a name repeats,
//! the FORM and LENGTH of the names, and the size of the batch up to the
//! service's request-size quota.
//!
//! The harness is the one [`super::codedeploy_lifecycle`] drives the rest of
//! this service with, so every case goes through the same front door a client
//! uses.

use serde_json::{json, Value};

use service_com_amazonaws_codedeploy_codedeploy_20141006 as codedeploy;

use crate::codedeploy_lifecycle::{error_code, Emulator};

/// The service role every deployment group here is created with.
const ROLE: &str = "arn:aws:iam::123456789012:role/CodeDeployRole";

/// The text AWS answers for this error class: the fixed sentence "The following
/// deployment groups cannot be retrieved for the application: ", the application
/// the batch was asked under, a newline, and the unretrievable names between
/// square brackets.
///
/// Deliberately a SECOND copy of the wording, composed here from the fixed text
/// and the suite's own request values: importing the handler's own template
/// would make the suite agree with whatever the handler happens to say.
fn partial_failure(application: &str, unretrievable: &[&str]) -> String {
    format!(
        "The following deployment groups cannot be retrieved for the application: \
         {application}\n[{}]",
        unretrievable.join(", ")
    )
}

/// Create `application` and then a deployment group per entry of `groups`, in
/// that order.
async fn seed(emulator: &Emulator, application: &str, groups: &[&str]) {
    emulator
        .ok("CreateApplication", json!({"applicationName": application}))
        .await;
    for group in groups {
        emulator
            .ok(
                "CreateDeploymentGroup",
                json!({
                    "applicationName": application,
                    "deploymentGroupName": group,
                    "serviceRoleArn": ROLE,
                }),
            )
            .await;
    }
}

/// Ask the batch reader for `names` under `application`, answering the HTTP
/// status and the parsed body.
async fn batch(emulator: &Emulator, application: &str, names: &[&str]) -> (u16, Value) {
    emulator
        .call(
            "BatchGetDeploymentGroups",
            json!({"applicationName": application, "deploymentGroupNames": names}),
        )
        .await
}

/// The `deploymentGroupName` of each entry of an answer, in answer order.
fn answered_names(body: &Value) -> Vec<String> {
    body["deploymentGroupsInfo"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|info| {
            info["deploymentGroupName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// `names` as owned strings, for comparison against an answer.
fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

/// Assert that the batch over `requested` answers `retrievable` and reports
/// exactly `unretrievable` in its `errorMessage`.
async fn assert_batch(
    emulator: &Emulator,
    case: &str,
    application: &str,
    requested: &[&str],
    retrievable: &[&str],
    unretrievable: &[&str],
) -> Value {
    let (status, body) = batch(emulator, application, requested).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the batch to be answered, got {status} {body:?}"
    );
    assert_eq!(
        answered_names(&body),
        owned(retrievable),
        "case {case:?}: expected the records {retrievable:?} in request order, got {body:?}"
    );
    let expected = if unretrievable.is_empty() {
        String::new()
    } else {
        partial_failure(application, unretrievable)
    };
    assert_eq!(
        body["errorMessage"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected errorMessage {expected:?}, got {:?} in {body:?}",
        body["errorMessage"]
    );
    body
}

// ---------------------------------------------------------------------------
// What the batch answers, and what it reports it could not
// ---------------------------------------------------------------------------

/// One batch to ask for: the names requested, the names whose records must come
/// back, and the names the `errorMessage` must enumerate.
struct Asked<'a> {
    case: &'a str,
    requested: &'a [&'a str],
    retrievable: &'a [&'a str],
    unretrievable: &'a [&'a str],
}

/// RULE: a batch is answered with the stored record of every requested name the
/// application holds a group under, and names it holds none under are reported
/// in `errorMessage` — in request order, each named once — while a batch that
/// resolved every name reports the empty no-error text.
#[tokio::test]
async fn an_answered_batch_reports_the_names_it_could_not_retrieve() {
    let emulator = Emulator::new();
    // Another application holding a group of its own: a group belongs to ONE
    // application, so its name is unretrievable under any other.
    seed(&emulator, "bgdg-other-app", &["elsewhere"]).await;

    // The applications the rows below are asked under differ in their own name
    // FORM as well as in the groups they hold: the second spans every
    // non-alphanumeric character the modelled pattern allows
    // (`smithy_query(query="shape",shape="DeploymentGroupName")`: length 1..100,
    // pattern ^[A-Za-z0-9+=,.@_-]*$).
    let applications: &[(&str, &[&str], &[Asked])] = &[
        (
            "bgdg-app",
            &["alpha", "beta", "gamma"],
            &[
                Asked {
                    case: "every stored group, in creation order",
                    requested: &["alpha", "beta", "gamma"],
                    retrievable: &["alpha", "beta", "gamma"],
                    unretrievable: &[],
                },
                Asked {
                    case: "a subset, out of creation order",
                    requested: &["gamma", "alpha"],
                    retrievable: &["gamma", "alpha"],
                    unretrievable: &[],
                },
                Asked {
                    case: "one stored group named twice",
                    requested: &["beta", "beta"],
                    retrievable: &["beta", "beta"],
                    unretrievable: &[],
                },
                Asked {
                    case: "one name the application holds no group under",
                    requested: &["alpha", "absent-one"],
                    retrievable: &["alpha"],
                    unretrievable: &["absent-one"],
                },
                Asked {
                    case: "two such names, reported in request order",
                    requested: &["absent-two", "beta", "absent-one"],
                    retrievable: &["beta"],
                    unretrievable: &["absent-two", "absent-one"],
                },
                Asked {
                    case: "no name the application holds a group under",
                    requested: &["absent-one", "absent-two"],
                    retrievable: &[],
                    unretrievable: &["absent-one", "absent-two"],
                },
                Asked {
                    case: "the same unretrievable name twice",
                    requested: &["absent-one", "absent-one"],
                    retrievable: &[],
                    unretrievable: &["absent-one"],
                },
                Asked {
                    case: "a group another application holds",
                    requested: &["alpha", "elsewhere"],
                    retrievable: &["alpha"],
                    unretrievable: &["elsewhere"],
                },
            ],
        ),
        (
            "bgdg+punctuation=,.@_-",
            &["g+1", "g=2", "g,3", "g.4", "g@5", "g_6", "g-7"],
            &[
                Asked {
                    case: "every stored group whose name carries punctuation",
                    requested: &["g+1", "g=2", "g,3", "g.4", "g@5", "g_6", "g-7"],
                    retrievable: &["g+1", "g=2", "g,3", "g.4", "g@5", "g_6", "g-7"],
                    unretrievable: &[],
                },
                Asked {
                    case: "a punctuated name the application holds no group under",
                    requested: &["g,3", "g+9", "g@5"],
                    retrievable: &["g,3", "g@5"],
                    unretrievable: &["g+9"],
                },
            ],
        ),
    ];

    for (application, groups, batches) in applications {
        seed(&emulator, application, groups).await;
        for asked in *batches {
            let case = format!("{application} asked for {}", asked.case);
            let body = assert_batch(
                &emulator,
                &case,
                application,
                asked.requested,
                asked.retrievable,
                asked.unretrievable,
            )
            .await;
            // Each answered record is the one the single reader answers, so the
            // partial-failure text is not standing in for a batch that answers
            // something of its own.
            let answered = body["deploymentGroupsInfo"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (position, name) in asked.retrievable.iter().enumerate() {
                let single = emulator
                    .ok(
                        "GetDeploymentGroup",
                        json!({"applicationName": application, "deploymentGroupName": name}),
                    )
                    .await["deploymentGroupInfo"]
                    .clone();
                assert_eq!(
                    answered[position], single,
                    "case {case:?}: expected entry {position} to be what GetDeploymentGroup \
                     answers for {name:?} ({single:?}), got {:?}",
                    answered[position]
                );
            }
        }
    }

    // The bounds of the modelled name length: an application and a group each
    // named with the longest name the service accepts, and an unretrievable
    // name of that same length — the text carries both in full.
    let long_application = "a".repeat(codedeploy::state::MAX_NAME_LENGTH);
    let long_group = "g".repeat(codedeploy::state::MAX_NAME_LENGTH);
    let long_absent = "z".repeat(codedeploy::state::MAX_NAME_LENGTH);
    seed(&emulator, &long_application, &[long_group.as_str()]).await;
    assert_batch(
        &emulator,
        "names at the modelled length maximum",
        &long_application,
        &[long_group.as_str(), long_absent.as_str()],
        &[long_group.as_str()],
        &[long_absent.as_str()],
    )
    .await;

    // The shortest name the model allows is one character, on both members.
    seed(&emulator, "b", &["g"]).await;
    assert_batch(
        &emulator,
        "names at the modelled length minimum",
        "b",
        &["g", "h"],
        &["g"],
        &["h"],
    )
    .await;
}

// ---------------------------------------------------------------------------
// How many names a batch may carry
// ---------------------------------------------------------------------------

/// RULE: the partial-failure text enumerates EVERY unretrievable name the batch
/// asked for, however many that is — up to the service's request-size quota,
/// one past which the batch is refused instead.
#[tokio::test]
async fn the_text_names_every_unretrievable_name_up_to_the_request_size_quota() {
    let emulator = Emulator::new();
    // The quota is the one `BatchLimitExceededException` states for every batch
    // reader of this service (`state::MAX_BATCH_SIZE`).
    let quota = codedeploy::state::MAX_BATCH_SIZE;
    let stored: Vec<String> = (0..quota / 2)
        .map(|index| format!("bulk-{index:03}"))
        .collect();
    let borrowed: Vec<&str> = stored.iter().map(String::as_str).collect();
    seed(&emulator, "bgdg-quota-app", &borrowed).await;

    // Rows differ along HOW MANY names the batch carries and how many of them
    // resolve: one, a handful, and a batch at exactly the quota that is half
    // stored and half not.
    let absent: Vec<String> = (0..quota)
        .map(|index| format!("never-{index:03}"))
        .collect();
    let cases: &[(&str, usize, usize)] = &[
        ("one stored and one unretrievable name", 1, 1),
        ("a handful of each", 4, 4),
        ("exactly the request-size quota, half of it unretrievable", quota / 2, quota / 2),
    ];

    for (case, present_count, absent_count) in cases {
        let requested: Vec<&str> = borrowed[..*present_count]
            .iter()
            .copied()
            .chain(absent[..*absent_count].iter().map(String::as_str))
            .collect();
        assert_batch(
            &emulator,
            case,
            "bgdg-quota-app",
            &requested,
            &borrowed[..*present_count],
            &absent[..*absent_count]
                .iter()
                .map(String::as_str)
                .collect::<Vec<&str>>(),
        )
        .await;
    }

    // One name past the quota is refused outright, not reported in band.
    let past_quota: Vec<String> = (0..=quota).map(|index| format!("over-{index:03}")).collect();
    let (status, body) = batch(
        &emulator,
        "bgdg-quota-app",
        &past_quota.iter().map(String::as_str).collect::<Vec<&str>>(),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "BatchLimitExceededException"),
        "case \"one name past the request-size quota\": expected a 400 \
         BatchLimitExceededException, got {status} {body:?}"
    );
}

// ---------------------------------------------------------------------------
// The text follows the store
// ---------------------------------------------------------------------------

/// RULE: which names are unretrievable is read from the store at call time — a
/// group created since an earlier batch is answered by a later one, and a group
/// deleted or renamed since becomes unretrievable under the name it no longer
/// has.
#[tokio::test]
async fn the_reported_names_follow_the_store_as_it_changes() {
    let emulator = Emulator::new();
    let application = "bgdg-moving-app";
    seed(&emulator, application, &["present"]).await;

    assert_batch(
        &emulator,
        "before the second group exists",
        application,
        &["present", "later"],
        &["present"],
        &["later"],
    )
    .await;

    emulator
        .ok(
            "CreateDeploymentGroup",
            json!({
                "applicationName": application,
                "deploymentGroupName": "later",
                "serviceRoleArn": ROLE,
            }),
        )
        .await;
    assert_batch(
        &emulator,
        "after the second group is created",
        application,
        &["present", "later"],
        &["present", "later"],
        &[],
    )
    .await;

    emulator
        .ok(
            "DeleteDeploymentGroup",
            json!({"applicationName": application, "deploymentGroupName": "present"}),
        )
        .await;
    assert_batch(
        &emulator,
        "after the first group is deleted",
        application,
        &["present", "later"],
        &["later"],
        &["present"],
    )
    .await;

    // A rename moves the record, so the old name reports as unretrievable and
    // the new one answers: the text is composed from the STORE, not from how the
    // request spelled the names.
    emulator
        .ok(
            "UpdateDeploymentGroup",
            json!({
                "applicationName": application,
                "currentDeploymentGroupName": "later",
                "newDeploymentGroupName": "renamed",
            }),
        )
        .await;
    assert_batch(
        &emulator,
        "after the surviving group is renamed",
        application,
        &["later", "renamed"],
        &["renamed"],
        &["later"],
    )
    .await;
}

// ---------------------------------------------------------------------------
// Refusals, and that reading changes nothing
// ---------------------------------------------------------------------------

/// RULE: a request the call cannot answer AT ALL is refused HTTP 400 with the
/// modelled error for that cause — the application, the member forms and the
/// batch size — rather than answered 200 with a partial-failure text.
#[tokio::test]
async fn a_request_that_cannot_be_answered_is_refused_with_its_modelled_error() {
    let emulator = Emulator::new();
    seed(&emulator, "bgdg-refusal-app", &["dg"]).await;

    let too_long = "n".repeat(codedeploy::state::MAX_NAME_LENGTH + 1);
    let cases: &[(&str, Value, &str)] = &[
        (
            "applicationName absent",
            json!({"deploymentGroupNames": ["dg"]}),
            "ApplicationNameRequiredException",
        ),
        (
            "applicationName empty",
            json!({"applicationName": "", "deploymentGroupNames": ["dg"]}),
            "ApplicationNameRequiredException",
        ),
        (
            "applicationName outside the modelled pattern",
            json!({"applicationName": "has spaces", "deploymentGroupNames": ["dg"]}),
            "InvalidApplicationNameException",
        ),
        (
            "an application that was never created",
            json!({"applicationName": "never-created", "deploymentGroupNames": ["dg"]}),
            "ApplicationDoesNotExistException",
        ),
        (
            "deploymentGroupNames absent",
            json!({"applicationName": "bgdg-refusal-app"}),
            "DeploymentGroupNameRequiredException",
        ),
        (
            "an empty list of deployment group names",
            json!({"applicationName": "bgdg-refusal-app", "deploymentGroupNames": []}),
            "DeploymentGroupNameRequiredException",
        ),
        (
            "an empty deployment group name in the batch",
            json!({"applicationName": "bgdg-refusal-app", "deploymentGroupNames": ["dg", ""]}),
            "DeploymentGroupNameRequiredException",
        ),
        (
            "a deployment group name outside the modelled pattern",
            json!({"applicationName": "bgdg-refusal-app", "deploymentGroupNames": ["has spaces"]}),
            "InvalidDeploymentGroupNameException",
        ),
        (
            "a deployment group name one character past the modelled maximum",
            json!({"applicationName": "bgdg-refusal-app", "deploymentGroupNames": [too_long]}),
            "InvalidDeploymentGroupNameException",
        ),
    ];

    for (case, request, expected) in cases {
        let (status, body) = emulator
            .call("BatchGetDeploymentGroups", request.clone())
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, *expected),
            "case {case:?}: expected a 400 {expected}, got {status} {body:?}"
        );
    }
}

/// RULE: reading a batch reports the store and changes nothing — two identical
/// batches answer the same, and a name reported as unretrievable is not created
/// by having been asked for.
#[tokio::test]
async fn reading_a_batch_changes_nothing_a_later_caller_sees() {
    let emulator = Emulator::new();
    let application = "bgdg-stable-app";
    seed(&emulator, application, &["stored"]).await;

    let first = assert_batch(
        &emulator,
        "the first read",
        application,
        &["stored", "asked-about"],
        &["stored"],
        &["asked-about"],
    )
    .await;
    let second = assert_batch(
        &emulator,
        "the second read",
        application,
        &["stored", "asked-about"],
        &["stored"],
        &["asked-about"],
    )
    .await;
    assert_eq!(
        first, second,
        "case \"two identical batches\": expected the same answer, got {first:?} then {second:?}"
    );

    let listed = emulator
        .ok(
            "ListDeploymentGroups",
            json!({"applicationName": application}),
        )
        .await;
    assert_eq!(
        listed["deploymentGroups"],
        json!(["stored"]),
        "case \"the listing behind the batch\": expected only the stored group, got {listed:?}"
    );
    let (status, body) = emulator
        .call(
            "GetDeploymentGroup",
            json!({"applicationName": application, "deploymentGroupName": "asked-about"}),
        )
        .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "DeploymentGroupDoesNotExistException"),
        "case \"the single reader for a name the batch reported\": expected a 400 \
         DeploymentGroupDoesNotExistException, got {status} {body:?}"
    );
}
