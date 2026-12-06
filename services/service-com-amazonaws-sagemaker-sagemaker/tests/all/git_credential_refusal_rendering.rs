// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the `@pattern` clause the two code-repository WRITERS state
//! for the members of a Git configuration — `CreateCodeRepository`'s `GitConfig` and
//! `UpdateCodeRepository`'s `GitConfigForUpdate`.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, via the
//! `Emulator` harness `inference_deployment_lifecycle` owns, so what these tests exercise
//! is what a real SDK client gets.
//!
//! The RULE under test, asserted over a TABLE of inputs rather than one call: a value
//! outside a member's modelled `@pattern` is refused 400 `ValidationException` quoting the
//! expression the WHOLE value must satisfy — an end the model ANCHORS loses that anchor
//! from the quoted text, and an end the model leaves OPEN is spelled with the unconstrained
//! run (`.*`) that end admits — with the submitted value echoed exactly once and the CHECK
//! still running the model's own anchored expression. It holds for every patterned member
//! of a Git configuration, in either writer, whatever the Region; a value INSIDE the
//! expression is accepted and read back through `DescribeCodeRepository`.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, message, Emulator, ACCOUNT};
use crate::rejection_fidelity::{clause, pattern_requirement, violations};

/// The expression a `SecretArn` value is told it must satisfy.
///
/// Source: `smithy_query(query="shape",shape="SecretArn")`, the shape both
/// `GitConfig$SecretArn` and `GitConfigForUpdate$SecretArn` target —
/// `^arn:aws[a-z\-]*:secretsmanager:[a-z0-9\-]*:[0-9]{12}:secret:`, anchored at its START
/// only, so the quoted text drops the `^` and spells the open end with the run it admits.
const SECRET_ARN_EXPRESSION: &str = r"arn:aws[a-z\-]*:secretsmanager:[a-z0-9\-]*:[0-9]{12}:secret:.*";

/// The expression a `GitConfig$RepositoryUrl` value is told it must satisfy.
///
/// Source: `smithy_query(query="shape",shape="GitConfigUrl")` —
/// `^https://([^/]+)/?.{3,1016}$`, anchored at BOTH ends, so both anchors go and no run is
/// added at either end.
const REPOSITORY_URL_EXPRESSION: &str = r"https://([^/]+)/?.{3,1016}";

/// The expression a `GitConfig$Branch` value is told it must satisfy.
///
/// Source: `smithy_query(query="shape",shape="Branch")` — `^[^ ~^:?*\[]+$`, anchored at
/// both ends; the `^` that OPENS its character class negates that class rather than
/// anchoring, so it stays.
const BRANCH_EXPRESSION: &str = r"[^ ~^:?*\[]+";

/// A repository URL every case that is not about `RepositoryUrl` carries, inside
/// `GitConfigUrl`'s modelled expression.
const REPOSITORY_URL: &str = "https://example.test/sim2real/model-training.git";

/// A `SecretArn` inside the modelled expression: `<partition>`, `<region>` and the text
/// after `secret:` are the parts the expression leaves to the caller.
fn secret_arn(partition: &str, region: &str, tail: &str) -> String {
    format!("arn:{partition}:secretsmanager:{region}:{ACCOUNT}:secret:{tail}")
}

/// The body both code-repository writers take: the repository's name and the Git
/// configuration to apply, which is the one member whose shape differs between them
/// (`GitConfig` on the create, `GitConfigForUpdate` on the update).
fn writer_body(name: &str, git_config: Value) -> Value {
    json!({ "CodeRepositoryName": name, "GitConfig": git_config })
}

/// The one clause a `@pattern` violation at `path` states, inside the envelope this
/// service words one finding with.
fn pattern_refusal(submitted: &str, path: &str, expression: &str) -> String {
    violations(&[clause(submitted, path, &pattern_requirement(expression))])
}

/// Assert that `refused` is the pattern refusal the rule states for `submitted` at `path`,
/// with the value echoed exactly once.
fn assert_pattern_refusal(
    case: &str,
    status: u16,
    refused: &Value,
    submitted: &str,
    path: &str,
    expression: &str,
) {
    assert_eq!(
        (status, error_code(refused).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
    );
    let stated = message(refused);
    assert_eq!(
        stated,
        pattern_refusal(submitted, path, expression),
        "case {case:?}: expected the whole-value expression quoted, got {stated:?}"
    );
    assert_eq!(
        stated.matches(submitted).count(),
        1,
        "case {case:?}: the submitted value is echoed exactly once, got {stated:?}"
    );
    assert!(
        !stated.contains("pattern: ^"),
        "case {case:?}: a quoted expression carries no start anchor, got {stated:?}"
    );
}

/// RULE: a `SecretArn` outside the modelled expression is refused by BOTH code-repository
/// writers with the same clause, quoting the expression the whole value must satisfy.
#[tokio::test]
async fn a_git_secret_outside_its_expression_is_refused_by_both_writers() {
    let emulator = Emulator::new();

    // The repository both writers are pointed at, so the only thing that can refuse a
    // case below is the constraint walk.
    let seeded = "git-credential-probe";
    let (status, created) = emulator
        .call(
            "CreateCodeRepository",
            &writer_body(
                seeded,
                json!({
                    "RepositoryUrl": REPOSITORY_URL,
                    "SecretArn": secret_arn("aws", "us-east-1", "seeded-credentials"),
                }),
            ),
        )
        .await;
    assert_eq!(
        status, 200,
        "seeding {seeded}: expected HTTP 200, got {status} with {created}"
    );

    // Rows differ along what the rule generalises over: which part of the ARN grammar the
    // value breaks (the service, the account's digit count, the Region's character set,
    // the `secret:` segment, the `arn:` prefix itself), its form (an ARN of another
    // service, a bare name, an otherwise valid ARN with a leading character — which the
    // model's START anchor is what refuses, though the quoted text carries no anchor), and
    // its length (a short name, a long parameter path).
    let valid = secret_arn("aws", "us-west-2", "sim2real-gitcred27e62c1fa695");
    let rows: Vec<(&str, String)> = vec![
        (
            "a Parameter Store parameter ARN",
            format!("arn:aws:ssm:us-west-2:{ACCOUNT}:parameter/sim2real-gitcred27e62c1fa695"),
        ),
        (
            "a KMS key ARN",
            format!("arn:aws:kms:eu-west-1:{ACCOUNT}:key/4d7f1a2b-0c3e-4f5a-8b9c-0d1e2f3a4b5c"),
        ),
        (
            "an account id one digit short",
            "arn:aws:secretsmanager:us-east-1:00000000000:secret:short-account".to_string(),
        ),
        (
            "an account id one digit long",
            "arn:aws:secretsmanager:us-east-1:0000000000000:secret:long-account".to_string(),
        ),
        (
            "a Region the Region grammar does not admit",
            secret_arn("aws", "US-EAST-1", "upper-case-region"),
        ),
        (
            "no secret segment at all",
            format!("arn:aws:secretsmanager:us-east-1:{ACCOUNT}:parameter/not-a-secret"),
        ),
        (
            "a bare secret name",
            "sim2real-gitcred27e62c1fa695".to_string(),
        ),
        (
            "an otherwise valid ARN with one character before it",
            format!(" {valid}"),
        ),
    ];

    for (case, submitted) in rows {
        for (operation, body) in [
            (
                "CreateCodeRepository",
                writer_body(
                    "git-credential-refused",
                    json!({ "RepositoryUrl": REPOSITORY_URL, "SecretArn": submitted }),
                ),
            ),
            (
                "UpdateCodeRepository",
                writer_body(seeded, json!({ "SecretArn": submitted })),
            ),
        ] {
            let (status, refused) = emulator.call(operation, &body).await;
            assert_pattern_refusal(
                &format!("{case} on {operation}"),
                status,
                &refused,
                &submitted,
                "gitConfig.secretArn",
                SECRET_ARN_EXPRESSION,
            );
        }
    }

    // The CHECK is still the model's own anchored expression, so nothing above was
    // registered and the seeded repository still holds the credentials it was created with.
    let described = emulator
        .ok(
            "DescribeCodeRepository",
            &json!({ "CodeRepositoryName": seeded }),
        )
        .await;
    assert_eq!(
        described["GitConfig"]["SecretArn"],
        json!(secret_arn("aws", "us-east-1", "seeded-credentials")),
        "case \"the seeded repository\": a refused update changes nothing, got {described}"
    );
    let (status, absent) = emulator
        .call(
            "DescribeCodeRepository",
            &json!({ "CodeRepositoryName": "git-credential-refused" }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case \"a refused create registers nothing\": expected the reader to refuse, got \
         {status} with {absent}"
    );
}

/// RULE: the same rendering holds for every patterned member of a Git configuration, so it
/// is a property of the violated SHAPE rather than of one member or one operation.
#[tokio::test]
async fn every_patterned_member_of_a_git_configuration_states_its_whole_value_expression() {
    let emulator = Emulator::new();

    // Rows differ along which end the model anchors (the secret ARN at its start only, the
    // URL and the branch at both), the member's position in the structure and the depth the
    // clause is stated at.
    let secret = format!("arn:aws:ssm:eu-central-1:{ACCOUNT}:parameter/git-credentials");
    let rows: Vec<(&str, Value, &str, &str, &str)> = vec![
        (
            "a secret ARN anchored at its start only",
            json!({ "RepositoryUrl": REPOSITORY_URL, "SecretArn": secret.clone() }),
            secret.as_str(),
            "gitConfig.secretArn",
            SECRET_ARN_EXPRESSION,
        ),
        (
            "a repository URL anchored at both ends",
            json!({ "RepositoryUrl": "http://example.test/sim2real/model-training.git" }),
            "http://example.test/sim2real/model-training.git",
            "gitConfig.repositoryUrl",
            REPOSITORY_URL_EXPRESSION,
        ),
        (
            "a branch whose name the branch grammar does not admit",
            json!({ "RepositoryUrl": REPOSITORY_URL, "Branch": "feature branch" }),
            "feature branch",
            "gitConfig.branch",
            BRANCH_EXPRESSION,
        ),
        (
            "a branch carrying a character the grammar excludes",
            json!({ "RepositoryUrl": REPOSITORY_URL, "Branch": "release~1" }),
            "release~1",
            "gitConfig.branch",
            BRANCH_EXPRESSION,
        ),
    ];

    for (case, git_config, submitted, path, expression) in rows {
        let (status, refused) = emulator
            .call(
                "CreateCodeRepository",
                &writer_body("git-member-probe", git_config),
            )
            .await;
        assert_pattern_refusal(case, status, &refused, submitted, path, expression);
    }
}

/// RULE: a Git credential INSIDE the modelled expression is accepted and read back exactly
/// as the request sent it — the rendering above changes what a refusal QUOTES and never
/// what the service admits.
#[tokio::test]
async fn a_git_secret_inside_its_expression_is_accepted_and_read_back() {
    let emulator = Emulator::new();

    // Rows differ along the parts the expression leaves open: the partition
    // (`aws[a-z\-]*`), the Region (`[a-z0-9\-]*`, which admits an empty one), and the text
    // after `secret:` (a plain name, the six-character suffix the console appends, a path,
    // and nothing at all), plus the Region the caller signs for.
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "the commercial partition and a plain name",
            "us-east-1",
            secret_arn("aws", "us-east-1", "sim2real-git"),
        ),
        (
            "the China partition and a console suffix",
            "cn-north-1",
            secret_arn("aws-cn", "cn-north-1", "sim2real-git-AbCdEf"),
        ),
        (
            "the GovCloud partition and a path-shaped name",
            "us-gov-west-1",
            secret_arn("aws-us-gov", "us-gov-west-1", "team/sim2real/git"),
        ),
        (
            "no Region in the ARN at all",
            "eu-west-1",
            secret_arn("aws", "", "regionless"),
        ),
        (
            "nothing after the secret segment",
            "ap-southeast-2",
            secret_arn("aws", "ap-southeast-2", ""),
        ),
    ];

    for (position, (case, region, submitted)) in rows.into_iter().enumerate() {
        let name = format!("git-credential-accepted-{position}");
        let created = emulator
            .call_in(
                region,
                "CreateCodeRepository",
                &writer_body(
                    &name,
                    json!({ "RepositoryUrl": REPOSITORY_URL, "SecretArn": submitted.clone() }),
                ),
            )
            .await;
        assert_eq!(
            created.0, 200,
            "case {case:?}: expected the create to be accepted, got {} with {}",
            created.0, created.1
        );
        let described = emulator
            .ok(
                "DescribeCodeRepository",
                &json!({ "CodeRepositoryName": name }),
            )
            .await;
        assert_eq!(
            described["GitConfig"]["SecretArn"],
            json!(submitted),
            "case {case:?}: expected the stored credential read back, got {described}"
        );

        // ...and the same value is accepted by the update path, which carries the secret
        // alone.
        let replaced = format!("{submitted}-rotated");
        let (status, updated) = emulator
            .call_in(
                region,
                "UpdateCodeRepository",
                &writer_body(&name, json!({ "SecretArn": replaced.clone() })),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the update to be accepted, got {status} with {updated}"
        );
        let described = emulator
            .ok(
                "DescribeCodeRepository",
                &json!({ "CodeRepositoryName": name }),
            )
            .await;
        assert_eq!(
            described["GitConfig"]["SecretArn"],
            json!(replaced),
            "case {case:?}: expected the rotated credential read back, got {described}"
        );
    }
}
