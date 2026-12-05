// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FORM of the handle this service mints for a MicroVM, driven
//! over the same router the emulator boots.
//!
//! RULE: `RunMicrovmResponse$microvmId` is "the unique identifier of the MicroVM"
//! (`smithy_query(query="operation",operation="RunMicrovm")`), a `MicrovmIdentifier` the
//! model constrains by length alone — 1..256 characters, no `@pattern` — so the FORM is
//! the service's. The handle it serves is the KIND PREFIX of the resource
//! (`state::MICROVM_ID_PREFIX`, the resource name the `{microvmIdentifier}` path label
//! carries) followed by ONE DRAWN lowercase hyphenated 8-4-4-4-12 UUID — the same form
//! every other identity this service mints is written in (a MicroVM image's `id`, a
//! build's `buildId`). So every handle this service mints carries that prefix and one
//! UUID: one byte length whatever the request asked for, nothing of the request in it,
//! and nothing of how many MicroVMs the store has run before it.
//!
//! RULE: that one handle is what EVERY path speaks — the run's own answer, the read, the
//! listing row and the `{microvmIdentifier}` path label in both forms the member
//! documents ("The ARN or ID of the MicroVm") — so a client that stores the handle
//! addresses the same MicroVM through all of them.
//!
//! Each test states its rule and exercises it over a SET of inputs; the values any one row
//! happens to carry are examples, not the specification. The wire harness (`emulator`,
//! `call`, `run_microvm`, …) is the one `microvm_lifecycle` owns.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_lambdamicrovms_lambdamicrovms::state::{
    FIRST_IMAGE_VERSION, MICROVM_ID_PREFIX,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::microvm_lifecycle::{
    as_uri_value, built_image, call, emulator, expected_microvm_arn, poll_until_microvm_state,
    run_microvm,
};

/// The drawn half of `handle`: everything after the prefix the service publishes, or
/// `None` when the handle does not open with that prefix at all.
fn drawn_half(handle: &str) -> Option<&str> {
    handle.strip_prefix(MICROVM_ID_PREFIX)
}

/// Why `handle` is not a MicroVM handle of the form this service mints, or `None` when it
/// is one: the published prefix, then one lowercase hyphenated 8-4-4-4-12 UUID and
/// nothing else — so a different group layout, an uppercase letter, a letter past `f` or
/// a trailing character is a defect, and the whole handle stays inside the member's
/// 1..256 length and its `^\S+$`-style no-whitespace reading. The group lengths, the
/// version nibble `4` and the variant nibble (one of `8`, `9`, `a`, `b`) are RFC 4122's,
/// the layout `service_common::uuid_from_random_bytes` writes.
fn handle_defect(handle: &str) -> Option<String> {
    let Some(token) = drawn_half(handle) else {
        return Some(format!("it does not open with {MICROVM_ID_PREFIX:?}"));
    };
    let groups: Vec<&str> = token.split('-').collect();
    let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
    if lengths != vec![8, 4, 4, 4, 12] {
        return Some(format!(
            "its drawn half holds groups of {lengths:?} characters rather than [8, 4, 4, 4, 12]"
        ));
    }
    if let Some(digit) = token
        .chars()
        .filter(|digit| *digit != '-')
        .find(|digit| !matches!(digit, '0'..='9' | 'a'..='f'))
    {
        return Some(format!(
            "its drawn half carries {digit:?}, which is no lowercase hexadecimal digit"
        ));
    }
    if !groups[2].starts_with('4') {
        return Some(format!(
            "its third group opens with {:?} rather than the version nibble '4'",
            groups[2].chars().next()
        ));
    }
    if !groups[3].starts_with(['8', '9', 'a', 'b']) {
        return Some(format!(
            "its fourth group opens with {:?}, which is no RFC 4122 variant nibble",
            groups[3].chars().next()
        ));
    }
    None
}

/// The `microvmId` of a 200 answer, asserted to be a handle of the minted form.
fn minted_handle(body: &Value, case: &str) -> String {
    let handle = body["microvmId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries a microvmId, got {body}"))
        .to_string();
    assert!(
        handle_defect(&handle).is_none(),
        "case {case:?}: expected {MICROVM_ID_PREFIX:?} and one lowercase hyphenated \
         8-4-4-4-12 UUID, got {handle:?} ({})",
        handle_defect(&handle).unwrap_or_default()
    );
    handle
}

/// `GET /2025-09-09/microvms/{microvmIdentifier}`.
async fn get_microvm(router: &MultiServiceRouter, identifier: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/2025-09-09/microvms/{}", as_uri_value(identifier)),
        None,
    )
    .await
}

/// Every `microvmId` `ListMicrovms` pages, in the order it serves them.
async fn listed_handles(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let mut handles: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let uri = match &token {
            None => "/2025-09-09/microvms".to_string(),
            Some(next) => format!("/2025-09-09/microvms?nextToken={next}"),
        };
        let (status, body) = call(router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the MicroVM listing got {status} {body}"
        );
        for row in body["items"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: items is a list, got {body}"))
        {
            handles.push(minted_handle(row, case));
        }
        token = body["nextToken"].as_str().map(str::to_string);
        if token.is_none() {
            return handles;
        }
    }
}

/// RULE: every MicroVM this service runs is handed a handle of the one minted form — the
/// published prefix and a fixed-width run of drawn lowercase hexadecimal digits — whatever
/// the launch asked for, and no two MicroVMs of a store share one.
#[tokio::test]
async fn every_launch_is_handed_a_handle_of_the_published_form() {
    let router = emulator();
    let image_arn = built_image(&router, "handle-form").await;
    let other_image_arn = built_image(&router, "handle-form-second").await;

    // Rows differ along what the launch CARRIES — which image and version it names, the
    // optional members it sets, and the duration it asks for, including the published
    // bound of `maximumDurationInSeconds` (@range 1..28800) — because none of that may
    // reach the handle: every row must be handed the same FORM.
    let rows: Vec<(&str, Value)> = vec![
        ("the required member alone", json!({"imageIdentifier": image_arn})),
        (
            "a second image of the same store",
            json!({"imageIdentifier": other_image_arn}),
        ),
        (
            "the image named with its version",
            json!({"imageIdentifier": image_arn, "imageVersion": FIRST_IMAGE_VERSION}),
        ),
        (
            "an execution role and a short duration",
            json!({
                "imageIdentifier": image_arn,
                "executionRoleArn": "arn:aws:iam::123456789012:role/microvm-exec",
                "maximumDurationInSeconds": 60,
            }),
        ),
        (
            "the maximum duration the model allows",
            json!({"imageIdentifier": image_arn, "maximumDurationInSeconds": 28_800}),
        ),
        (
            "a client token of the caller's own",
            json!({"imageIdentifier": image_arn, "clientToken": "handle-form-token"}),
        ),
    ];

    let mut handed: Vec<String> = Vec::new();
    for (case, body) in rows {
        let (status, answer) = run_microvm(&router, body.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: RunMicrovm got {status} {answer}"
        );
        let handle = minted_handle(&answer, case);
        // Nothing of the request reaches the handle: no member the row carried appears in
        // it, so a client cannot read the launch back out of the identifier.
        for value in body.as_object().into_iter().flatten() {
            let (member, carried) = value;
            if let Some(text) = carried.as_str() {
                assert!(
                    !handle.contains(text),
                    "case {case:?}: the handle {handle:?} carries the request's \
                     {member:?} ({text:?})"
                );
            }
        }
        handed.push(handle);
    }

    let distinct: BTreeSet<&String> = handed.iter().collect();
    assert_eq!(
        distinct.len(),
        handed.len(),
        "each MicroVM is handed its own handle, got {handed:?}"
    );
}

/// RULE: a launch REPEATED with the client token of one already performed is the same
/// launch, so it is answered with the handle already minted rather than a second one —
/// the handle is the resource's, not the call's.
#[tokio::test]
async fn a_repeated_launch_is_answered_with_the_handle_already_minted() {
    let router = emulator();
    let image_arn = built_image(&router, "handle-idempotent").await;

    // Rows differ along the token the launch carries, so two tokens mint two handles and
    // one token minted twice yields one.
    for case in ["first token", "second token"] {
        let body = json!({"imageIdentifier": image_arn, "clientToken": case});
        let (status, first) = run_microvm(&router, body.clone()).await;
        assert_eq!(status, 200, "case {case:?}: RunMicrovm got {status} {first}");
        let (status, again) = run_microvm(&router, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the repeat got {status} {again}"
        );
        assert_eq!(
            minted_handle(&again, case),
            minted_handle(&first, case),
            "case {case:?}: the repeat is answered with the handle already minted"
        );
    }
}

/// RULE: the minted handle is the ONE handle every path speaks: the read and the listing
/// row report it byte for byte, and it addresses its MicroVM as a `{microvmIdentifier}`
/// path label in both forms the member documents — the id itself and the ARN this service
/// minted for it.
#[tokio::test]
async fn one_handle_addresses_the_microvm_through_every_path() {
    let router = emulator();
    let image_arn = built_image(&router, "handle-paths").await;

    // Rows: one MicroVM per launch, enough of them that the listing's ORDER can be
    // compared with the order they were run in — which is the record's own, because a
    // drawn handle carries none.
    const LAUNCHES: usize = 4;
    let mut handed: Vec<String> = Vec::new();
    for index in 0..LAUNCHES {
        let case = format!("launch {index}");
        let (status, answer) = run_microvm(&router, json!({"imageIdentifier": image_arn})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: RunMicrovm got {status} {answer}"
        );
        handed.push(minted_handle(&answer, &case));
    }

    for handle in &handed {
        // Rows: the two forms `MicrovmIdentifier` documents, each addressing the same
        // record and each echoing the handle unchanged.
        for (case, identifier) in [
            ("the id itself", handle.clone()),
            ("the MicroVM's own ARN", expected_microvm_arn(handle)),
        ] {
            let (status, body) = get_microvm(&router, &identifier).await;
            assert_eq!(
                status, 200,
                "case {case:?} ({identifier:?}): GetMicrovm got {status} {body}"
            );
            assert_eq!(
                body["microvmId"].as_str(),
                Some(handle.as_str()),
                "case {case:?}: the read echoes the handle it was addressed by, got {body}"
            );
        }
    }

    assert_eq!(
        listed_handles(&router, "creation order").await,
        handed,
        "the listing pages the MicroVMs in the order they were run, got {handed:?}"
    );
}

/// `POST /2025-09-09/microvms/{microvmIdentifier}/{asked}` — the suspend and resume a
/// caller asks for (`smithy_query(query="operation",operation="SuspendMicrovm,ResumeMicrovm")`,
/// both with an EMPTY output, so the handle is read back through `GetMicrovm`).
async fn transition(router: &MultiServiceRouter, identifier: &str, asked: &str) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/2025-09-09/microvms/{}/{asked}", as_uri_value(identifier)),
        None,
    )
    .await
}

/// RULE: the minted handle belongs to the MicroVM and not to the call that returned it,
/// so the one value is reported unchanged in EVERY run state the MicroVM passes through —
/// and it carries the minted form in each of them, which is what a client that stored the
/// handle re-sends for the rest of the MicroVM's life.
#[tokio::test]
async fn one_handle_names_the_microvm_in_every_run_state_it_passes_through() {
    let router = emulator();
    let image_arn = built_image(&router, "handle-lifecycle").await;

    let (status, answer) = run_microvm(&router, json!({"imageIdentifier": image_arn})).await;
    assert_eq!(status, 200, "RunMicrovm got {status} {answer}");
    let handle = minted_handle(&answer, "the launch");
    assert_eq!(
        answer["state"].as_str(),
        Some("PENDING"),
        "the launch answers the state it starts in, got {answer}"
    );

    // Rows: the run states this MicroVM reaches, in the order a client drives it there —
    // the ones the clock owes on its own and the ones a call asks for. Source:
    // `smithy_query(query="shape",shape="MicrovmState")`.
    let rows: [(&str, Option<&str>); 4] = [
        ("RUNNING", None),
        ("SUSPENDED", Some("suspend")),
        ("RUNNING", Some("resume")),
        ("TERMINATED", Some("terminate")),
    ];

    for (state, asked) in rows {
        let case = format!("the MicroVM in {state}");
        match asked {
            None => {}
            Some("terminate") => {
                let (status, body) = call(
                    &router,
                    "DELETE",
                    &format!("/2025-09-09/microvms/{}", as_uri_value(&handle)),
                    None,
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: TerminateMicrovm got {status} {body}"
                );
            }
            Some(asked) => {
                let (status, body) = transition(&router, &handle, asked).await;
                assert_eq!(status, 200, "case {case:?}: {asked} got {status} {body}");
            }
        }
        // The CONDITION, looked at again until it holds: the state the call started is
        // owed by the clock, never by how fast this host runs.
        poll_until_microvm_state(&router, &case, &handle, state).await;

        let (status, body) = get_microvm(&router, &handle).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetMicrovm got {status} {body}"
        );
        assert_eq!(
            minted_handle(&body, &case),
            handle,
            "case {case:?}: the read reports the handle the launch minted, got {body}"
        );
    }
}
