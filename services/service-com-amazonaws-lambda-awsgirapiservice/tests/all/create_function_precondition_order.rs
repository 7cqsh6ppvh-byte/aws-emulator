// SPDX-License-Identifier: CC0-1.0

//! The ORDER `CreateFunction` screens a create's preconditions in.
//!
//! RULE: a create is judged in a fixed order — the constraints its own members declare
//! first, then the EXECUTION ROLE the function would run as, and only then the DEPLOYMENT
//! PACKAGE the request points at — so a request that fails two of those at once is refused
//! for the EARLIEST one, and nothing is created. A role this account's IAM answers cannot be
//! assumed is therefore reported as `InvalidParameterValueException` "The role defined for
//! the function cannot be assumed by Lambda." even when the package reference the same
//! request carries resolves to nothing, and a member outside its own constraint is reported
//! before either.
//!
//! Why the order is contract: the role is a precondition of the FUNCTION, while an image
//! reference or an Amazon S3 object is a precondition of its PACKAGE — a client whose role
//! is still propagating has to be told to wait for the role rather than to go and fix an
//! image.
//!
//! The rows span what the rule generalises over: which package reference is unresolvable and
//! in which WAY (a repository the registry holds nothing for, a tag nothing was pushed
//! under, a registry of another Region, an Amazon S3 object whose bucket nothing holds),
//! crossed with whether the role is one IAM answers about — because the refusal has to be
//! the role's on one side of that cross and the package's on the other. The second suite
//! spans the member-constraint leg across the bound the model states for it, with both an
//! unassumable role and an unresolvable image standing behind it.
//!
//! IAM and Amazon S3 are mounted BESIDE Lambda on one engine, exactly as
//! `core/router/src/lib.rs` mounts them: the role each row names is the record IAM's own
//! `CreateRole` persisted, and the bucket a row misses is one Amazon S3's own store holds
//! nothing for.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The role each row names is created through IAM's own `CreateRole` by the helper a sibling
// suite publishes, so one spelling of that call serves every suite of this crate.
use crate::capacity_provider_operator_role::{given_role, trust};
use crate::function_lifecycle::{
    create_function, json_call, package_bytes, router_on, seed_image, zip_file, Answer, ACCOUNT,
    REGION,
};
use crate::s3_package_source::message;

/// The service principal a function's execution role has to admit for Lambda to assume it.
const LAMBDA_PRINCIPAL: &str = "lambda.amazonaws.com";

/// A principal that is NOT this service, so a role trusting only it is one IAM answers
/// Lambda cannot assume.
const OTHER_PRINCIPAL: &str = "ec2.amazonaws.com";

/// AWS's refusal of an execution role Lambda cannot assume.
const NOT_ASSUMABLE: &str = "The role defined for the function cannot be assumed by Lambda.";

/// The wire error code a refused precondition carries, and the status both legs answer.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";
const VALIDATION: &str = "ValidationException";
const REFUSAL_STATUS: u16 = 400;

/// The length the model bounds `ImageConfig.WorkingDirectory` at
/// (`smithy_query(query="shape", shape="ImageConfig")`: `WorkingDirectory` is a string of
/// `@length(min: 0, max: 1000)`).
const WORKING_DIRECTORY_MAX: usize = 1000;

/// Lambda, IAM and Amazon S3 over ONE engine: the role is resolved in the service that owns
/// roles and the package object in the one that owns objects, so neither answer is a copy
/// this suite made.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// An image URI of this account's registry in `region`, addressing `repository` by `selector`
/// (a `:tag` or an `@sha256:…` digest).
fn image_uri(region: &str, repository: &str, selector: &str) -> String {
    format!("{ACCOUNT}.dkr.ecr.{region}.amazonaws.com/{repository}{selector}")
}

/// The repository this suite PUSHES an image to, so a row can miss a tag of a repository
/// that really exists rather than only a repository that does not.
const HELD_REPOSITORY: &str = "precondition-order-held";

/// A digest of the right shape that nothing was pushed under.
const UNPUSHED_DIGEST: &str =
    "@sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// A bucket no `CreateBucket` is made for, so Amazon S3 holds no record of it and answers
/// `NoSuchBucket` for the package read.
const UNHELD_BUCKET: &str = "precondition-order-no-bucket";

/// One row: the package members a create carries, and the sentence the PACKAGE precondition
/// refuses them with once the role has been accepted.
struct Row {
    case: &'static str,
    members: Value,
    package_refusal: String,
}

/// The table: one row per way a deployment package's reference fails to resolve.
fn rows() -> Vec<Row> {
    let absent_repository = image_uri(REGION, "precondition-order-absent", UNPUSHED_DIGEST);
    let unpushed_tag = image_uri(REGION, HELD_REPOSITORY, ":never-pushed");
    let other_region = image_uri("eu-west-1", HELD_REPOSITORY, ":latest");
    vec![
        Row {
            case: "an image of a repository the registry holds nothing for",
            members: json!({
                "PackageType": "Image",
                "Code": { "ImageUri": absent_repository.clone() },
            }),
            package_refusal: format!(
                "Source image {absent_repository} does not exist. Provide a valid source image."
            ),
        },
        Row {
            case: "an image tag nothing was pushed under, in a repository that exists",
            members: json!({
                "PackageType": "Image",
                "Code": { "ImageUri": unpushed_tag.clone() },
            }),
            package_refusal: format!(
                "Source image {unpushed_tag} does not exist. Provide a valid source image."
            ),
        },
        Row {
            case: "an image of another Region's registry",
            members: json!({
                "PackageType": "Image",
                "Code": { "ImageUri": other_region.clone() },
            }),
            package_refusal: format!(
                "Source image {other_region} is not valid. Provide a valid source image."
            ),
        },
        Row {
            case: "an Amazon S3 object whose bucket nothing holds",
            members: json!({
                "PackageType": "Zip",
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Code": { "S3Bucket": UNHELD_BUCKET, "S3Key": "package.zip" },
            }),
            // Amazon S3's own answer about a bucket it holds no record of, relayed inside
            // Lambda's own sentence for a package read that was not served.
            package_refusal: "Error occurred while GetObject. S3 Error Code: NoSuchBucket. \
                              S3 Error Message: The specified bucket does not exist"
                .to_string(),
        },
    ]
}

/// The create request a row makes under `role`, named `name`.
fn create_body(name: &str, role: &str, members: &Value) -> Value {
    let mut body = json!({ "FunctionName": name, "Role": role });
    let (Some(target), Some(members)) = (body.as_object_mut(), members.as_object()) else {
        panic!("the row's members are a JSON object");
    };
    for (member, value) in members {
        target.insert(member.clone(), value.clone());
    }
    body
}

/// What a `GetFunction` on `name` answered.
async fn read_function(router: &MultiServiceRouter, name: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("/2015-03-31/functions/{name}"),
        &Value::Null,
    )
    .await
}

/// Assert that `answer` is the refusal `expected` under the code `code`, and that the create
/// it answered left no function called `name` behind.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    answer: &Answer,
    code: &str,
    expected: &str,
) {
    assert_eq!(
        answer.status,
        REFUSAL_STATUS,
        "case {case:?}: expected {REFUSAL_STATUS}, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    let answered = answer.error_code();
    assert_eq!(
        answered, code,
        "case {case:?}: expected the error code {code:?}, got {answered:?}"
    );
    let worded = message(answer);
    assert_eq!(
        worded.as_deref(),
        Some(expected),
        "case {case:?}: expected {expected:?}, got {worded:?}"
    );
    let read = read_function(router, name).await;
    assert_eq!(
        read.status,
        404,
        "case {case:?}: a refused create must leave no function behind, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
}

/// RULE (above): the execution role is screened BEFORE the deployment package the request
/// points at, so each row's refusal is the role's when IAM answers the role cannot be
/// assumed, and the package's own when the role is accepted.
#[tokio::test]
async fn the_execution_role_is_screened_before_the_package_it_names() {
    let (router, engine) = emulator();
    // A repository that really holds an image, so the rows that miss a TAG of it are not
    // also missing the repository.
    seed_image(&engine, &image_uri(REGION, HELD_REPOSITORY, ":latest")).await;
    let unassumable = given_role(
        &router,
        "setup",
        "precondition-order-unassumable",
        &trust("Allow", OTHER_PRINCIPAL),
    )
    .await;
    let assumable = given_role(
        &router,
        "setup",
        "precondition-order-assumable",
        &trust("Allow", LAMBDA_PRINCIPAL),
    )
    .await;

    for (index, row) in rows().iter().enumerate() {
        // (which role the create names, the sentence the create must be refused with)
        let legs: [(&str, &str, &str); 2] = [
            (
                "a role IAM answers cannot be assumed",
                unassumable.as_str(),
                NOT_ASSUMABLE,
            ),
            (
                "a role IAM answers this service may assume",
                assumable.as_str(),
                row.package_refusal.as_str(),
            ),
        ];
        for (leg, (role_leg, role, expected)) in legs.into_iter().enumerate() {
            let case = format!("{} with {role_leg}", row.case);
            let name = format!("precondition-order-{index}-{leg}");
            let answer = create_function(&router, &create_body(&name, role, &row.members)).await;
            assert_refused(&router, &case, &name, &answer, INVALID_PARAMETER, expected).await;
        }
    }
}

/// RULE (above): a member outside the constraint its own shape declares is refused before
/// the role and before the package, so the rows past the bound answer the member's clause
/// while the rows inside it fall through to the role refusal — with the same unassumable
/// role and the same unresolvable image standing behind every row.
#[tokio::test]
async fn a_member_outside_its_constraint_is_refused_before_the_role() {
    let (router, _engine) = emulator();
    let unassumable = given_role(
        &router,
        "setup",
        "precondition-order-member-unassumable",
        &trust("Allow", OTHER_PRINCIPAL),
    )
    .await;
    let absent_image = image_uri(REGION, "precondition-order-member-absent", UNPUSHED_DIGEST);

    // (case, how long the working directory is, whether the constraint admits that length)
    let lengths: &[(&str, usize, bool)] = &[
        ("the shortest value", 1, true),
        ("well inside the bound", 64, true),
        ("one below the bound", WORKING_DIRECTORY_MAX - 1, true),
        ("at the bound", WORKING_DIRECTORY_MAX, true),
        ("one past the bound", WORKING_DIRECTORY_MAX + 1, false),
        ("well past the bound", WORKING_DIRECTORY_MAX + 128, false),
    ];

    for (index, (case, length, admitted)) in lengths.iter().enumerate() {
        // An absolute path, as the member names one.
        let directory = format!("/{}", "a".repeat(length.saturating_sub(1)));
        let name = format!("precondition-order-member-{index}");
        let answer = create_function(
            &router,
            &create_body(
                &name,
                &unassumable,
                &json!({
                    "PackageType": "Image",
                    "ImageConfig": { "WorkingDirectory": directory },
                    "Code": { "ImageUri": absent_image.clone() },
                }),
            ),
        )
        .await;
        let (code, expected) = if *admitted {
            // The input is valid, so the next precondition decides: the role, not the image.
            (INVALID_PARAMETER, NOT_ASSUMABLE.to_string())
        } else {
            (
                VALIDATION,
                format!(
                    "1 validation error detected: Value '{directory}' at \
                     'imageConfig.workingDirectory' failed to satisfy constraint: Member must \
                     have length less than or equal to {WORKING_DIRECTORY_MAX}"
                ),
            )
        };
        assert_refused(&router, case, &name, &answer, code, &expected).await;
    }
}

/// RULE (the role leg of that order, over the answers IAM can give about a role): the role a
/// create names is resolved against THIS account's IAM, and every answer that says this
/// service cannot assume it — a name the account holds no role under, as much as a role it
/// holds whose trust policy withholds the principal — refuses the create with Lambda's fixed
/// sentence and stores nothing. A value IAM answers NOTHING about, which is a role of another
/// account, is served and stored as supplied.
///
/// The rows differ along what IAM answers and along the form of the ARN: unheld at the
/// account root, unheld under a path, unheld under a name holding every character class the
/// model's `RoleArn` pattern admits, held and withholding, held and admitting, and another
/// account's role in this partition and in another.
#[tokio::test]
async fn a_role_iam_answers_cannot_be_assumed_is_refused_and_stores_nothing() {
    let (router, _engine) = emulator();
    let held_admitting = given_role(
        &router,
        "setup",
        "precondition-order-role-admitting",
        &trust("Allow", LAMBDA_PRINCIPAL),
    )
    .await;
    let held_withholding = given_role(
        &router,
        "setup",
        "precondition-order-role-withholding",
        &trust("Allow", OTHER_PRINCIPAL),
    )
    .await;

    // (what IAM answers about the role, the role ARN the create names, whether it is served)
    let rows: Vec<(&str, String, bool)> = vec![
        (
            "a name this account's IAM holds no role under",
            format!("arn:aws:iam::{ACCOUNT}:role/precondition-order-never-created"),
            false,
        ),
        (
            "an unheld role under a path",
            format!("arn:aws:iam::{ACCOUNT}:role/service-role/precondition-order-never-created"),
            false,
        ),
        (
            // Every character class the model's `RoleArn` pattern admits in a role name
            // (`smithy_query(query="shape", shape="RoleArn")`).
            "an unheld role name holding every admitted character class",
            format!("arn:aws:iam::{ACCOUNT}:role/a_b-1+2=3,4.5@6"),
            false,
        ),
        (
            "a role this account's IAM holds, trusting another service",
            held_withholding,
            false,
        ),
        (
            "a role this account's IAM holds, trusting this service",
            held_admitting,
            true,
        ),
        (
            "another account's role, which this account's IAM answers nothing about",
            "arn:aws:iam::123456789012:role/remote-exec".to_string(),
            true,
        ),
        (
            "another partition's role in another account",
            "arn:aws-us-gov:iam::123456789012:role/remote-exec".to_string(),
            true,
        ),
    ];

    for (index, (case, role, served)) in rows.iter().enumerate() {
        let name = format!("precondition-order-role-{index}");
        // A package that resolves, so the ROLE is the only precondition in question.
        let members = json!({
            "Runtime": "python3.12",
            "Handler": "lambda_function.lambda_handler",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        });
        let answer = create_function(&router, &create_body(&name, role, &members)).await;
        if *served {
            assert_eq!(
                answer.status,
                201,
                "case {case:?}: a role IAM answers nothing against must create the function, \
                 got {} {}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            let stored = read_function(&router, &name).await;
            let reported = stored
                .json()
                .pointer("/Configuration/Role")
                .and_then(Value::as_str)
                .map(str::to_string);
            assert_eq!(
                reported.as_deref(),
                Some(role.as_str()),
                "case {case:?}: the function must run as the role the request named, got \
                 {reported:?}"
            );
        } else {
            assert_refused(
                &router,
                case,
                &name,
                &answer,
                INVALID_PARAMETER,
                NOT_ASSUMABLE,
            )
            .await;
        }
    }
}

/// A create that passes every precondition is still created, and the package resolution that
/// now runs AFTER the role is what pins the function to the registry's own digest: the
/// ordering moved the role check, it did not drop the image lookup.
#[tokio::test]
async fn a_create_past_every_precondition_resolves_its_image() {
    let (router, engine) = emulator();
    let repository = "precondition-order-created";
    let image = image_uri(REGION, repository, ":v1");
    let digest = seed_image(&engine, &image).await;
    let role = given_role(
        &router,
        "setup",
        "precondition-order-created-role",
        &trust("Allow", LAMBDA_PRINCIPAL),
    )
    .await;

    let name = "precondition-order-created";
    let answer = create_function(
        &router,
        &create_body(
            name,
            &role,
            &json!({
                "PackageType": "Image",
                "ImageConfig": { "WorkingDirectory": "/var/task" },
                "Code": { "ImageUri": image.clone() },
            }),
        ),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "expected 201 from a create past every precondition, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );

    // Round trip: the read reports the stored working directory and the repository pinned to
    // the digest the REGISTRY minted for the pushed image.
    let read = read_function(&router, name).await;
    let body = read.json();
    let expected_resolved = format!("{}@{digest}", image_uri(REGION, repository, ""));
    let resolved = body
        .pointer("/Code/ResolvedImageUri")
        .and_then(Value::as_str)
        .map(str::to_string);
    assert_eq!(
        resolved.as_deref(),
        Some(expected_resolved.as_str()),
        "expected the stored package to be pinned to {expected_resolved:?}, got {resolved:?}"
    );
    let reported = body
        .pointer("/Configuration/ImageConfigResponse/ImageConfig/WorkingDirectory")
        .and_then(Value::as_str)
        .map(str::to_string);
    assert_eq!(
        reported.as_deref(),
        Some("/var/task"),
        "expected the stored working directory to be read back, got {}",
        String::from_utf8_lossy(&read.body)
    );
}
