// SPDX-License-Identifier: CC0-1.0

//! WHERE a container-image function's `ImageConfig` members are judged, relative to the
//! image its code names.
//!
//! RULE: a `CreateFunction` is judged against the CONSTRAINTS ITS MEMBERS DECLARE before any
//! resource it names is looked up, so a value outside one of those constraints is refused on
//! that member — `1 validation error detected: Value '<value>' at '<member>' failed to
//! satisfy constraint: <requirement>`, HTTP 400 — whether or not the image the request names
//! exists, and nothing is created; a value the constraint ADMITS is a valid input, and the
//! call then goes on to resolve the image, which is where a reference naming nothing pushed
//! is refused.
//!
//! The member under test is `ImageConfig.WorkingDirectory`, whose length the model bounds at
//! 1000 (`smithy_query(query="shape", shape="ImageConfig,WorkingDirectory")`: `WorkingDirectory`
//! is a string of `@length(min: 0, max: 1000)`).
//!
//! The rows differ along what the rule generalises over: where the value sits relative to
//! that bound (the shortest value, well inside it, one below it, AT it, one past it, well
//! past it) crossed with whether the image the request names EXISTS — because the ordering is
//! exactly what makes the answer the same on both sides of that cross.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::function_lifecycle::{create_function, json_call, router_on, seed_image, Answer, ROLE};

/// The length the model bounds `ImageConfig.WorkingDirectory` at.
const WORKING_DIRECTORY_MAX: usize = 1000;

/// The status a refused create answers.
const REFUSAL_STATUS: u16 = 400;

/// The image this suite PUSHES, which a create naming it resolves.
const HELD_IMAGE: &str = "000000000000.dkr.ecr.us-east-1.amazonaws.com/image-config:latest";

/// An image reference of the same registry that nothing was pushed under, which is what a
/// create naming it is refused on — once its input is valid.
const ABSENT_IMAGE: &str = "000000000000.dkr.ecr.us-east-1.amazonaws.com/image-config-absent:latest";

/// The `message` of a wire error, under either casing the JSON envelopes use.
fn message(answer: &Answer) -> Option<String> {
    answer.string("message").or_else(|| answer.string("Message"))
}

/// The body of an answer, for a failing assertion to report.
fn body_of(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// A working directory of `length` characters: an absolute path, as the member names one.
fn working_directory(length: usize) -> String {
    format!("/{}", "a".repeat(length.saturating_sub(1)))
}

/// RULE (above): `ImageConfig.WorkingDirectory` is judged against the length the model bounds
/// it at BEFORE the image is resolved, so a value past that bound is refused on the member
/// whether the image exists or not, and a value inside it reaches the image resolution.
#[tokio::test]
async fn an_over_long_working_directory_is_refused_before_the_image_is_resolved() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    seed_image(&engine, HELD_IMAGE).await;

    // (case, the length of the working directory, whether the length is admitted)
    let rows: &[(&str, usize, bool)] = &[
        ("the shortest value", 1, true),
        ("well inside the bound", 128, true),
        ("one below the bound", WORKING_DIRECTORY_MAX - 1, true),
        ("at the bound", WORKING_DIRECTORY_MAX, true),
        ("one past the bound", WORKING_DIRECTORY_MAX + 1, false),
        ("well past the bound", WORKING_DIRECTORY_MAX + 224, false),
    ];

    for (case, length, admitted) in rows {
        let directory = working_directory(*length);
        // The same request against an image this registry HOLDS and against one it does not:
        // the input is judged first, so a value past the bound is refused the same way on
        // both, and a value inside it is answered by what the image resolution found.
        for (existence, image) in [
            ("an image that exists", HELD_IMAGE),
            ("an image that does not", ABSENT_IMAGE),
        ] {
            let name = format!("image-config-{length}-{}", existence.len());
            let created = create_function(
                &router,
                &json!({
                    "FunctionName": name,
                    "Role": ROLE,
                    "PackageType": "Image",
                    "ImageConfig": { "WorkingDirectory": directory },
                    "Code": { "ImageUri": image },
                }),
            )
            .await;
            let read = json_call(
                &router,
                "GET",
                &format!("/2015-03-31/functions/{name}"),
                &Value::Null,
            )
            .await;
            let row = format!("{case} with {existence}");

            if !*admitted {
                assert_eq!(
                    created.status,
                    REFUSAL_STATUS,
                    "case {row:?}: expected {REFUSAL_STATUS}, got {} {}",
                    created.status,
                    body_of(&created)
                );
                let expected = format!(
                    "1 validation error detected: Value '{directory}' at \
                     'imageConfig.workingDirectory' failed to satisfy constraint: Member must \
                     have length less than or equal to {WORKING_DIRECTORY_MAX}"
                );
                let worded = message(&created);
                assert_eq!(
                    worded.as_deref(),
                    Some(expected.as_str()),
                    "case {row:?}: expected the member's own clause, got {worded:?}"
                );
                // Nothing was created, so the follow-up read reports no function at all.
                assert_eq!(
                    read.status,
                    404,
                    "case {row:?}: a refused create must leave no function behind, got {} {}",
                    read.status,
                    body_of(&read)
                );
                continue;
            }

            if image == ABSENT_IMAGE {
                // The input is valid, so the call reached the image resolution — which is
                // where a reference naming nothing pushed is refused.
                assert_eq!(
                    created.status,
                    REFUSAL_STATUS,
                    "case {row:?}: expected {REFUSAL_STATUS}, got {} {}",
                    created.status,
                    body_of(&created)
                );
                let expected =
                    format!("Source image {image} does not exist. Provide a valid source image.");
                let worded = message(&created);
                assert_eq!(
                    worded.as_deref(),
                    Some(expected.as_str()),
                    "case {row:?}: expected the image resolution's own refusal, got {worded:?}"
                );
                assert_eq!(
                    read.status,
                    404,
                    "case {row:?}: a refused create must leave no function behind, got {} {}",
                    read.status,
                    body_of(&read)
                );
                continue;
            }

            assert_eq!(
                created.status,
                201,
                "case {row:?}: expected 201, got {} {}",
                created.status,
                body_of(&created)
            );
            // Round trip: the working directory the create stored is the one a read reports.
            let reported = read
                .json()
                .pointer("/Configuration/ImageConfigResponse/ImageConfig/WorkingDirectory")
                .and_then(Value::as_str)
                .map(str::to_string);
            assert_eq!(
                reported.as_deref(),
                Some(directory.as_str()),
                "case {row:?}: expected the stored working directory to be read back, got {}",
                body_of(&read)
            );
        }
    }
}
