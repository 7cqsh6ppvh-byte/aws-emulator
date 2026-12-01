// SPDX-License-Identifier: CC0-1.0

//! Cover for the two input-rejection classes the operations that address ONE build or ONE
//! batch build keep apart, driven over the wire the router serves: `POST /` with
//! `X-Amz-Target: CodeBuild_20161006.<Operation>` on awsJson1_1.
//!
//! The rules under test:
//!
//! 1. an identifier whose FORM cannot name a build (or a batch build) is refused with 400
//!    `InvalidInputException` BEFORE any lookup — CodeBuild's fixed sentence for that
//!    resource kind — while a WELL-FORMED identifier this account holds nothing under keeps
//!    each operation's own absent answer, and one given in ARN form resolves to the record it
//!    names. A client told "invalid input" knows the request can never succeed; one told
//!    "not found" waits or re-creates, which is why the two classes must stay apart;
//! 2. a request that addresses one build or batch build and carries NO identifier at all is
//!    refused at the service level, stating what the member takes — the resource's id or its
//!    ARN — rather than with a structural required-member clause for a member the model marks
//!    neither `@required` nor with a message;
//! 3. where the refusal falls through to the shared constraint envelope, a clause about a
//!    bounded LIST quotes the list the request submitted rather than the framework's count of
//!    it, and an enumerated type's value set is listed in the order CodeBuild lists it.
//!
//! Each table spans the class rather than one value: every way an identifier can lack the
//! structure its kind has, against the well-formed values that must still be answered from
//! the store.

use serde_json::{json, Value};
use service_com_amazonaws_codebuild_codebuild_20161006::state;

use crate::identifier_shape_refusals::message;
use crate::project_build_lifecycle::{
    batch_enabled, call, create_project, emulator, error_type, expected_arn, start_build, REGION,
};

/// A well-formed uuid half for a resource id this service never minted: every id it mints
/// derives its uuid from the project, the sequence number and the start instant, so a uuid
/// built from `nth` alone is never one of them.
fn synthetic_uuid(nth: usize) -> String {
    format!("00000000-0000-8000-8000-{nth:012}")
}

/// Which kind of resource an operation addresses, and so which sentence a value that cannot
/// name one is refused with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// One build (`StopBuild`, `RetryBuild`).
    Build,
    /// One batch build (`StopBuildBatch`, `RetryBuildBatch`).
    BuildBatch,
}

impl Kind {
    /// The sentence CodeBuild states for a value that cannot name a resource of this kind.
    fn invalid_identifier(self) -> &'static str {
        match self {
            Self::Build => state::INVALID_BUILD_ID_MESSAGE,
            Self::BuildBatch => state::INVALID_BUILD_BATCH_ID_MESSAGE,
        }
    }

    /// The sentence CodeBuild states for a request of this kind that carries no identifier.
    fn identifier_required(self) -> &'static str {
        match self {
            Self::Build => state::BUILD_IDENTIFIER_REQUIRED_MESSAGE,
            Self::BuildBatch => state::BUILD_BATCH_IDENTIFIER_REQUIRED_MESSAGE,
        }
    }
}

/// Every operation that addresses ONE build or ONE batch build by a plain-string identifier,
/// with the kind of resource it addresses.
///
/// `smithy_query(query="operation", operation="StopBuild,RetryBuild,StopBuildBatch,\
/// RetryBuildBatch")`: each declares exactly one identifier member, `id`, targeting
/// `NonEmptyString` — so the model constrains nothing but its emptiness and the FORM rule
/// belongs to the service.
const IDENTIFIER_ADDRESSED_OPERATIONS: [(&str, Kind); 4] = [
    ("StopBuild", Kind::Build),
    ("RetryBuild", Kind::Build),
    ("StopBuildBatch", Kind::BuildBatch),
    ("RetryBuildBatch", Kind::BuildBatch),
];

/// Every way a value can lack the structure a per-project resource id has, each in a value of
/// its own, plus the ARNs that name something OTHER than a resource of `kind`.
///
/// A build is keyed by `<projectName>:<uuid>` and named by its `build/<id>` ARN; a batch build
/// by the same id and its `build-batch/<id>` ARN — so an ARN of the other resource kind, of
/// another resource of this service or of another service entirely carries no identifier of
/// this kind at all. `project` is the project the values are written around, so a row names a
/// project that really exists where that could matter.
fn unstructured_identifiers(kind: Kind, project: &str) -> Vec<(&'static str, String)> {
    let held_shape = format!("{project}:{}", synthetic_uuid(7));
    let mut rows = vec![
        ("a bare project name", project.to_string()),
        (
            "a bare uuid",
            "00000000-0000-8000-8000-000000000000".to_string(),
        ),
        ("a project with no uuid half", format!("{project}:")),
        ("a uuid with no project half", format!(":{}", synthetic_uuid(1))),
        ("the separator alone", ":".to_string()),
        (
            "a second half that is not a uuid",
            format!("{project}:not-a-uuid"),
        ),
        (
            "a second half one hex digit short of a uuid",
            format!("{project}:00000000-0000-8000-8000-00000000000"),
        ),
        (
            "a well-formed id with a suffix",
            format!("{held_shape}-not-this-one"),
        ),
        (
            "a project ARN rather than the resource's own",
            state::project_arn(REGION, project),
        ),
        (
            "another service's ARN",
            "arn:aws:s3:::bucket/key".to_string(),
        ),
    ];
    // The ARN of the OTHER kind of work a project runs: a build ARN names no batch build and a
    // batch build ARN names no build.
    rows.push(match kind {
        Kind::Build => (
            "a batch build's ARN rather than a build's",
            expected_arn(&format!("build-batch/{held_shape}")),
        ),
        Kind::BuildBatch => (
            "a build's ARN rather than a batch build's",
            expected_arn(&format!("build/{held_shape}")),
        ),
    });
    rows
}

/// The request `operation` sends to address `identifier`.
fn addressing_body(identifier: &str) -> Value {
    json!({"id": identifier})
}

/// RULE 1, the refusing half: a value that cannot name a build — or a batch build — is refused
/// with 400 `InvalidInputException` stating CodeBuild's fixed sentence for that resource kind,
/// ahead of any lookup, and the sentence quotes neither the value nor an ARN.
///
/// The rows span the class twice over: every way a value can fail to be a per-project resource
/// id, against every operation that addresses one build or one batch build.
#[tokio::test]
async fn every_identifier_addressed_operation_refuses_a_value_of_neither_form() {
    let router = emulator();
    create_project(&router, "form-proj", batch_enabled()).await;

    for (operation, kind) in IDENTIFIER_ADDRESSED_OPERATIONS {
        for (row, identifier) in unstructured_identifiers(kind, "form-proj") {
            let case = format!("{operation} for {row}");
            let (status, body) = call(&router, operation, addressing_body(&identifier)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} with {body}"
            );
            assert_eq!(
                error_type(&body),
                "InvalidInputException",
                "case {case:?}: expected InvalidInputException, got {body}"
            );
            assert_eq!(
                message(&body),
                kind.invalid_identifier(),
                "case {case:?}: expected CodeBuild's invalid-identifier sentence, got {body}"
            );
            assert!(
                !message(&body).contains(&identifier),
                "case {case:?}: the sentence must not echo the value, got {body}"
            );
        }
    }
}

/// RULE 1, the other half: a WELL-FORMED identifier this account holds no record under is not a
/// malformed value, so each operation answers it as it answers an absent resource — the
/// modelled `ResourceNotFoundException`, worded as that operation words it.
///
/// The rows span the forms a well-formed identifier takes: the documented `<project>:<uuid>`
/// shape never minted, and that same id in the resource's own ARN form.
#[tokio::test]
async fn a_well_formed_identifier_keeps_each_operations_absent_answer() {
    let router = emulator();
    create_project(&router, "form-absent", batch_enabled()).await;

    let absent = format!("form-absent:{}", synthetic_uuid(3));
    // (operation, the identifier as sent, the sentence that operation states for it)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "StopBuild",
            absent.clone(),
            format!("Build {absent} does not exist"),
        ),
        (
            "StopBuild",
            expected_arn(&format!("build/{absent}")),
            format!("Build {} does not exist", expected_arn(&format!("build/{absent}"))),
        ),
        (
            "RetryBuild",
            absent.clone(),
            format!(
                "Build cannot be found: {}",
                expected_arn(&format!("build/{absent}"))
            ),
        ),
        (
            "RetryBuild",
            expected_arn(&format!("build/{absent}")),
            format!(
                "Build cannot be found: {}",
                expected_arn(&format!("build/{absent}"))
            ),
        ),
        (
            "StopBuildBatch",
            absent.clone(),
            format!("BuildBatch {absent} does not exist"),
        ),
        (
            "StopBuildBatch",
            expected_arn(&format!("build-batch/{absent}")),
            format!(
                "BuildBatch {} does not exist",
                expected_arn(&format!("build-batch/{absent}"))
            ),
        ),
        (
            "RetryBuildBatch",
            absent.clone(),
            format!("BuildBatch cannot be found: {absent}"),
        ),
        (
            "RetryBuildBatch",
            expected_arn(&format!("build-batch/{absent}")),
            format!(
                "BuildBatch cannot be found: {}",
                expected_arn(&format!("build-batch/{absent}"))
            ),
        ),
    ];

    for (operation, identifier, expected) in rows {
        let case = format!("{operation} for {identifier}");
        let (status, body) = call(&router, operation, addressing_body(&identifier)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_type(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body}"
        );
        assert_eq!(
            message(&body),
            expected,
            "case {case:?}: expected the operation's own absent-resource sentence, got {body}"
        );
    }
}

/// RULE 1, the admitted form: an identifier given as the resource's own ARN names the same
/// record its id does, so the operation acts on that record — which is what makes the ARN form
/// an identifier rather than a value refused on form.
///
/// The rows span both resource kinds and both kinds of action: a stop, which must leave the
/// record `STOPPED`, and a retry, which must mint a build of the same project.
#[tokio::test]
async fn an_identifier_in_arn_form_resolves_to_the_record_it_names() {
    let router = emulator();
    create_project(&router, "form-arn", batch_enabled()).await;

    // A stop addressed by the build's ARN ends the build that ARN names.
    let build = start_build(&router, json!({"projectName": "form-arn"})).await;
    let build_id = build["id"].as_str().unwrap_or_default().to_string();
    let build_arn = build["arn"].as_str().unwrap_or_default().to_string();
    let (status, stopped) = call(&router, "StopBuild", addressing_body(&build_arn)).await;
    assert_eq!(
        status, 200,
        "StopBuild by ARN: expected 200, got {status} with {stopped}"
    );
    assert_eq!(
        stopped["build"]["id"],
        json!(build_id),
        "StopBuild by ARN must act on the build that ARN names, got {stopped}"
    );
    assert_eq!(
        stopped["build"]["buildStatus"],
        json!("STOPPED"),
        "StopBuild by ARN must stop that build, got {stopped}"
    );

    // A retry addressed by the same ARN restarts that build.
    let (status, retried) = call(&router, "RetryBuild", addressing_body(&build_arn)).await;
    assert_eq!(
        status, 200,
        "RetryBuild by ARN: expected 200, got {status} with {retried}"
    );
    assert_eq!(
        retried["build"]["projectName"],
        json!("form-arn"),
        "RetryBuild by ARN must build the project the ARN's build belongs to, got {retried}"
    );
    assert_ne!(
        retried["build"]["id"],
        json!(build_id),
        "RetryBuild mints a build of its own, got {retried}"
    );

    // And a stop addressed by a BATCH build's ARN ends the batch that ARN names.
    let (status, started) = call(
        &router,
        "StartBuildBatch",
        json!({"projectName": "form-arn"}),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartBuildBatch: expected 200, got {status} with {started}"
    );
    let batch_id = started["buildBatch"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let batch_arn = started["buildBatch"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (status, stopped) = call(&router, "StopBuildBatch", addressing_body(&batch_arn)).await;
    assert_eq!(
        status, 200,
        "StopBuildBatch by ARN: expected 200, got {status} with {stopped}"
    );
    assert_eq!(
        stopped["buildBatch"]["id"],
        json!(batch_id),
        "StopBuildBatch by ARN must act on the batch that ARN names, got {stopped}"
    );
    assert_eq!(
        stopped["buildBatch"]["buildBatchStatus"],
        json!("STOPPED"),
        "StopBuildBatch by ARN must stop that batch build, got {stopped}"
    );
}

/// RULE 1, the Region half: an identifier given as an ARN of THIS service names a resource of
/// ONE Region, and the Region a call addresses is the one it was signed for — so an ARN naming
/// another Region addresses nothing this call could reach and is refused with the sentence
/// naming the field at fault, ahead of any lookup. A region field that is no Region AT ALL is
/// the field rule this crate already applies to every operation addressed by an ARN: the
/// region is refused as invalid before the resource segment behind it is read.
///
/// The rows span the Regions an ARN can name other than the caller's (two real Regions) and
/// both resource kinds, the values a region field can carry that are no Region (a code naming
/// no Region, and an empty field), and the control: the same id in the caller's own Region,
/// which IS answered from the store.
#[tokio::test]
async fn an_arn_naming_another_region_is_refused_on_the_region() {
    let router = emulator();
    create_project(&router, "region-arn", batch_enabled()).await;
    let addressed = format!("region-arn:{}", synthetic_uuid(5));

    // (the operation, the ARN resource prefix the resource it addresses is named by, the
    // sentence an ARN of another Region is refused with)
    let addressing: [(&str, &str, &str); 4] = [
        (
            "StopBuild",
            "build/",
            state::BUILD_ARN_REGION_MISMATCH_MESSAGE,
        ),
        (
            "RetryBuild",
            "build/",
            state::BUILD_ARN_REGION_MISMATCH_MESSAGE,
        ),
        (
            "StopBuildBatch",
            "build-batch/",
            state::BUILD_BATCH_ARN_REGION_MISMATCH_MESSAGE,
        ),
        (
            "RetryBuildBatch",
            "build-batch/",
            state::BUILD_BATCH_ARN_REGION_MISMATCH_MESSAGE,
        ),
    ];

    for (operation, prefix, expected) in addressing {
        // A Region other than the one the harness signs for ([`REGION`]).
        for region in ["us-east-1", "eu-west-1"] {
            let case = format!("{operation} for an ARN in region {region:?}");
            let identifier =
                format!("arn:aws:codebuild:{region}:000000000000:{prefix}{addressed}");
            let (status, body) = call(&router, operation, addressing_body(&identifier)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} with {body}"
            );
            assert_eq!(
                error_type(&body),
                "InvalidInputException",
                "case {case:?}: expected InvalidInputException, got {body}"
            );
            assert_eq!(
                message(&body),
                expected,
                "case {case:?}: expected CodeBuild's region-mismatch sentence, got {body}"
            );
        }

        // A region field that names no Region at all is refused ON THE FIELD, with this
        // crate's one sentence for it — the same answer every other ARN-addressed operation
        // of this service gives such a value.
        for region in ["us-east-9", ""] {
            let case = format!("{operation} for an ARN whose region is {region:?}");
            let identifier =
                format!("arn:aws:codebuild:{region}:000000000000:{prefix}{addressed}");
            let (status, body) = call(&router, operation, addressing_body(&identifier)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} with {body}"
            );
            assert_eq!(
                error_type(&body),
                "InvalidInputException",
                "case {case:?}: expected InvalidInputException, got {body}"
            );
            assert_eq!(
                message(&body),
                state::invalid_arn_region_message(region),
                "case {case:?}: expected CodeBuild's invalid-region sentence, got {body}"
            );
        }

        // The control: the same id in the caller's own Region is an identifier, so the
        // request is answered on the record it addresses — which this account does not hold.
        let case = format!("{operation} for an ARN in the caller's region");
        let identifier = expected_arn(&format!("{prefix}{addressed}"));
        let (status, body) = call(&router, operation, addressing_body(&identifier)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_type(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body}"
        );
    }
}

/// RULE 2: a request that addresses one build or batch build and carries no identifier at all
/// is refused with 400 `InvalidInputException` stating what the member takes — the resource's
/// id or its ARN — with nothing of the request interpolated.
///
/// The rows span the two operations whose `id` the model leaves optional and both shapes such
/// a request takes: nothing at all, and a request that carries the operation's OTHER member
/// but no identifier. The member sent as JSON `null` is not among them: `id` targets a string,
/// so a null there is a body this service cannot read into the modelled input at all, which is
/// the deserialization layer's own answer rather than a constraint refusal.
#[tokio::test]
async fn a_request_naming_no_resource_states_what_the_member_takes() {
    let router = emulator();

    // Both operations whose model declares `id` without `@required`
    // (`smithy_query(query="shape", shape="RetryBuildInput,RetryBuildBatchInput")`).
    for (operation, kind) in [("RetryBuild", Kind::Build), ("RetryBuildBatch", Kind::BuildBatch)] {
        for (form, body) in [
            ("the member omitted", json!({})),
            (
                "another member but no identifier",
                json!({"idempotencyToken": "no-id-at-all"}),
            ),
        ] {
            let case = format!("{operation} with {form}");
            let (status, answer) = call(&router, operation, body).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} with {answer}"
            );
            assert_eq!(
                error_type(&answer),
                "InvalidInputException",
                "case {case:?}: expected InvalidInputException, got {answer}"
            );
            assert_eq!(
                message(&answer),
                kind.identifier_required(),
                "case {case:?}: expected CodeBuild's required-identifier sentence, got {answer}"
            );
            for leaked in ["constraint", "null", "'id'"] {
                assert!(
                    !message(&answer).contains(leaked),
                    "case {case:?}: the sentence must not name {leaked:?}, got {answer}"
                );
            }
        }
    }
}

/// The `@length` maximum the model puts on `CommandExecutionIds`
/// (`smithy_query(query="shape", shape="CommandExecutionIds")`: `@length(min: 1, max: 100)`).
const COMMAND_EXECUTION_IDS_MAXIMUM: usize = 100;

/// RULE 3, the quoted collection: a list of command-execution ids past the maximum the model
/// allows is refused with the shared constraint envelope — which names the member, states the
/// model's bound and QUOTES the list the request sent, its elements in request order, comma
/// separated, in brackets — rather than the `<n> items` count the framework's walk stores in
/// place of a value it has no rendering for.
///
/// The rows span the published bound itself (accepted) and sizes past it, and the ids are
/// written so the quoted list proves the ORDER as well as the elements.
#[tokio::test]
async fn an_over_long_command_execution_id_list_quotes_the_list_it_was_sent() {
    let router = emulator();
    create_project(&router, "cmd-bounds", json!({})).await;
    let sandbox_id = format!("cmd-bounds:{}", synthetic_uuid(2));

    // At the bound the request is served from the store: the refusal is about being PAST it.
    let at_bound: Vec<String> = (0..COMMAND_EXECUTION_IDS_MAXIMUM)
        .map(|nth| format!("exec-{nth:03}"))
        .collect();
    let (status, answer) = call(
        &router,
        "BatchGetCommandExecutions",
        json!({"sandboxId": sandbox_id, "commandExecutionIds": at_bound}),
    )
    .await;
    assert_eq!(
        status, 200,
        "{COMMAND_EXECUTION_IDS_MAXIMUM} ids: the published bound must be accepted, got \
         {status} with {answer}"
    );

    for size in [
        COMMAND_EXECUTION_IDS_MAXIMUM + 1,
        COMMAND_EXECUTION_IDS_MAXIMUM + 25,
    ] {
        let over: Vec<String> = (0..size).map(|nth| format!("exec-{nth:03}")).collect();
        let case = format!("{size} command-execution ids");
        let (status, body) = call(
            &router,
            "BatchGetCommandExecutions",
            json!({"sandboxId": sandbox_id, "commandExecutionIds": over}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_type(&body),
            "InvalidInputException",
            "case {case:?}: expected InvalidInputException, got {body}"
        );
        assert_eq!(
            message(&body),
            format!(
                "1 validation error detected: Value '[{}]' at 'commandExecutionIds' failed to \
                 satisfy constraint: Member must have length less than or equal to \
                 {COMMAND_EXECUTION_IDS_MAXIMUM}",
                over.join(", ")
            ),
            "case {case:?}: expected the envelope quoting the submitted list, got {body}"
        );
        assert!(
            !message(&body).contains(" items"),
            "case {case:?}: the clause must quote the list rather than count it, got {body}"
        );
    }
}

/// The order CodeBuild lists `RetryBuildBatchType`'s values in inside the shared constraint
/// envelope: the order the front door's own table of those values is walked, which for this
/// type is neither the model's declaration order (`RETRY_ALL_BUILDS, RETRY_FAILED_BUILDS`,
/// `smithy_query(query="shape", shape="RetryBuildBatchType")`) nor a sorted one.
///
/// `pub(crate)`: the literal is pinned HERE, and the suite that drives the same refusal as one
/// row of `RetryBuildBatch`'s own cover reads it from here rather than deriving it the way the
/// implementation does.
pub(crate) const STATED_RETRY_TYPE_VALUE_SET: &str = "RETRY_FAILED_BUILDS, RETRY_ALL_BUILDS";

/// RULE 3, the value set: a `retryType` outside its enumerated type is refused with the shared
/// constraint envelope listing that type's values in the order CodeBuild lists them.
///
/// The rows span the forms an unmodelled value takes: a token of the right shape, a modelled
/// value in the wrong case, one with a trailing space, and the empty string.
#[tokio::test]
async fn an_enumerated_value_set_is_stated_in_the_order_codebuild_lists_it() {
    let router = emulator();
    create_project(&router, "retry-enum", batch_enabled()).await;
    let addressed = format!("retry-enum:{}", synthetic_uuid(4));

    for value in ["RETRY_EVERYTHING", "retry_all_builds", "RETRY_ALL_BUILDS ", ""] {
        let case = format!("retryType {value:?}");
        let (status, body) = call(
            &router,
            "RetryBuildBatch",
            json!({"id": addressed, "retryType": value}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_type(&body),
            "InvalidInputException",
            "case {case:?}: expected InvalidInputException, got {body}"
        );
        assert_eq!(
            message(&body),
            format!(
                "1 validation error detected: Value '{value}' at 'retryType' failed to satisfy \
                 constraint: Member must satisfy enum value set: [{STATED_RETRY_TYPE_VALUE_SET}]"
            ),
            "case {case:?}: expected the value set in the order CodeBuild lists it, got {body}"
        );
    }
}
