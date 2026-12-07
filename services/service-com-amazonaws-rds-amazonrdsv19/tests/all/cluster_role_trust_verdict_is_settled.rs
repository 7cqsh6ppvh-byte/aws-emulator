// SPDX-License-Identifier: CC0-1.0

//! The verdict `AddRoleToDBCluster` reaches on a role's TRUST, over a client's whole retry
//! loop rather than over one call.
//!
//! The rule under test: **the verdict is decided by the stored trust policy of the role the
//! request names and it is SETTLED. A role whose trust policy lets the service principal
//! Amazon RDS acts under perform `sts:AssumeRole` on it is associated by the FIRST call and
//! reported under `DBCluster$AssociatedRoles` with the terminal `ACTIVE` status from the
//! first read onwards. A role whose trust policy does not is refused HTTP 400
//! `InvalidParameterValue` with ONE fixed sentence on EVERY attempt — however many a
//! retrying client makes, and whether it makes them before or after an association is in
//! place — and each of those refusals changes NOTHING the cluster reports: it records no
//! association, leaves the associations already in place exactly as they were, leaves the
//! cluster `available`, and consumes none of the cluster's capacity for associations, so a
//! trusted role offered after them is still taken.**
//!
//! WHY it matters: the documented way to enable an Aurora Amazon S3 integration is to call
//! `AddRoleToDBCluster` and retry while that one sentence is the answer, then read the
//! association back out of `DescribeDBClusters`. That loop terminates only if a role the
//! service MAY assume stops being refused, and the sentence only means "not resolvable yet,
//! retry" if a role it may NOT assume keeps it for as long as the client keeps asking. A
//! service that answered the sentence intermittently — or that let a refused attempt leave a
//! trace on the cluster — would leave such a client polling with no verdict either way, which
//! is the failure this suite exists to rule out.
//!
//! What ONE call decides is pinned by the suites beside this one, each over its own dimension:
//! the CALL the association is recorded through by [`crate::cluster_role_trust_at_every_entry`],
//! the trust-document forms by [`crate::postgres_s3_import_role_trust`], the order the role and
//! the feature name are judged in by
//! [`crate::role_integration_refusal_is_decided_by_the_role`], and each refusal's code and
//! sentence by [`crate::iam_role_association_refusals`]. The dimension THIS suite adds is the
//! SEQUENCE: that one decision is the same over every call of a retry loop and in either
//! position relative to an association that holds, which is the shape a client drives the
//! surface in and which none of those suites states. The role rows are shared with them on
//! purpose — a rule over a sequence still has to hold for each form of the thing decided.
//!
//! The rows span what the rule generalises over: the engine family the cluster runs and the
//! `FeatureName` that family publishes for an association (`DescribeDBEngineVersions`'
//! `SupportedFeatureNames`, which is where a client reads them), what is wrong with the role
//! (another service's principal; the snapshot-export principal, which is a principal of this
//! same service but not the one an association acts under; an allow of the principal denied
//! beside it; another STS action granted to the principal instead of the assume; and an ARN of
//! the modelled form IAM holds no role under), the POSITION of the attempts relative to the
//! association that holds, and how many attempts are made.
//!
//! IAM is mounted beside this service on ONE engine, exactly as the assembled router mounts
//! them, so every role named here is one that service really holds (or really does not) and
//! the trust document read is the one it stored. The sentence is spelled out in this file
//! rather than taken from the code under test.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, expect_error, expect_ok, text};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{
    associated_roles, available_cluster, emulator, role_with_trust_document,
};

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The canonical account id every generated emulator presents, so the ARN of the role IAM
/// holds nothing under is one this emulator could have minted.
const ACCOUNT: &str = "000000000000";

/// The `DBCluster$Status` an association is recorded in, which every attempt below leaves the
/// cluster in.
const AVAILABLE: &str = "available";

/// The `Status` an association that holds is reported under: the terminal value of
/// `DBClusterRole$Status`, whose non-terminal one is `PENDING`.
const ACTIVE: &str = "ACTIVE";

/// What a role Amazon RDS cannot take on is refused with: the Query API's code for a parameter
/// value it does not accept, and the ONE fixed sentence that refusal carries — no part of it is
/// taken from the request or from this emulator's state.
const REFUSAL_STATUS: u16 = 400;
const REFUSAL_CODE: &str = "InvalidParameterValue";
const REFUSAL_MESSAGE: &str = "IAM role ARN value is invalid or does not include the required \
                               permissions for: AWS_ROLE_INTEGRATION";

/// How many times one mistrusted role is offered in each position: the claim is about EVERY
/// attempt a retrying client makes, so a single call cannot settle it.
const ATTEMPTS: usize = 3;

/// The trust document of a role the service MAY take on, naming the principal as a string —
/// the form "Setting up IAM roles to access Amazon S3" (Amazon RDS User Guide) writes it in.
const TRUSTED: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
    "Principal":{"Service":"rds.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// A second such document, naming the principal in a LIST beside another service: the role
/// offered after the refusals, so the row that proves nothing was consumed is not the same
/// document as the row that was accepted before them.
const ALSO_TRUSTED: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
    "Principal":{"Service":["ec2.amazonaws.com","rds.amazonaws.com"]},
    "Action":"sts:AssumeRole"}]}"#;

/// One engine row: the family the cluster runs and a `FeatureName` that family publishes for a
/// role association.
struct Engine {
    case: &'static str,
    /// What the row's cluster and roles are named after, so two rows cannot see each other's.
    slug: &'static str,
    engine: &'static str,
    feature: &'static str,
}

const ENGINES: &[Engine] = &[
    Engine {
        case: "the S3 import feature of the Aurora PostgreSQL family",
        slug: "apg-import",
        engine: "aurora-postgresql",
        feature: "s3Import",
    },
    Engine {
        case: "the S3 export feature of the Aurora PostgreSQL family",
        slug: "apg-export",
        engine: "aurora-postgresql",
        feature: "s3Export",
    },
    Engine {
        case: "a machine learning integration of the Aurora MySQL family",
        slug: "amy-sagemaker",
        engine: "aurora-mysql",
        feature: "SageMaker",
    },
];

/// One mistrust row: what is wrong with the role the attempts name.
struct Mistrust {
    case: &'static str,
    /// What the role is named after, under the row's cluster identifier.
    slug: &'static str,
    /// The trust document IAM is to hold the role under, or `None` for a row whose ARN names
    /// no role IAM holds at all.
    document: Option<&'static str>,
}

const MISTRUSTS: &[Mistrust] = &[
    Mistrust {
        case: "a trust policy naming another service's principal",
        slug: "other-service",
        document: Some(
            r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
                "Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
        ),
    },
    Mistrust {
        case: "a trust policy naming the snapshot-export principal of this same service",
        slug: "export-principal",
        document: Some(
            r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
                "Principal":{"Service":"export.rds.amazonaws.com"},
                "Action":"sts:AssumeRole"}]}"#,
        ),
    },
    Mistrust {
        case: "a trust policy whose allow of the principal is denied beside it",
        slug: "allow-then-deny",
        document: Some(
            r#"{"Version":"2012-10-17","Statement":[
                {"Effect":"Allow","Principal":{"Service":"rds.amazonaws.com"},
                 "Action":"sts:AssumeRole"},
                {"Effect":"Deny","Principal":{"Service":"rds.amazonaws.com"},
                 "Action":"sts:AssumeRole"}]}"#,
        ),
    },
    Mistrust {
        case: "a trust policy granting the principal another STS action instead of the assume",
        slug: "another-sts-action",
        document: Some(
            r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
                "Principal":{"Service":"rds.amazonaws.com"},"Action":"sts:TagSession"}]}"#,
        ),
    },
    Mistrust {
        case: "an ARN of the modelled form that IAM holds no role under",
        slug: "held-by-nobody",
        document: None,
    },
];

/// The row's DB cluster, through the fixture's one create, waited on until it reports
/// [`AVAILABLE`] — the state an association is recorded in.
///
/// The CONDITION is polled for, never a span: the transition is owed on this service's own
/// clock, and the loop this test target shares has a deadline generous beside it.
async fn cluster_that_is_available(router: &MultiServiceRouter, row: &Engine, identifier: &str) {
    available_cluster(router, identifier, row.engine).await;
    let read = params!["DBClusterIdentifier" => identifier].to_vec();
    poll_until(
        row.case,
        "the DB cluster",
        || call(router, "DescribeDBClusters", &read),
        |status, body| status == 200 && text(body, "Status") == AVAILABLE,
    )
    .await;
}

/// One `AddRoleToDBCluster` call for `role_arn`.
async fn add_role(
    router: &MultiServiceRouter,
    identifier: &str,
    role_arn: &str,
    feature: &str,
) -> (u16, String) {
    call(
        router,
        "AddRoleToDBCluster",
        &params![
            "DBClusterIdentifier" => identifier,
            "RoleArn" => role_arn,
            "FeatureName" => feature,
        ],
    )
    .await
}

/// Offer `role_arn` once and assert it is refused the one way a role the service cannot take on
/// is refused: the status, the code and the whole sentence.
async fn expect_the_trust_refusal(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    role_arn: &str,
    feature: &str,
) {
    let body = expect_error(
        case,
        add_role(router, identifier, role_arn, feature).await,
        REFUSAL_STATUS,
        REFUSAL_CODE,
    );
    let message = text(&body, "Message");
    assert_eq!(
        message, REFUSAL_MESSAGE,
        "case {case:?}: expected the fixed role-integration sentence {REFUSAL_MESSAGE:?}, got \
         {message:?}"
    );
}

/// What the cluster REPORTS right now: its own status and the `(RoleArn, FeatureName, Status)`
/// of every association in place, asserted against what the rule says they must be.
async fn expect_reported(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    expected: &[(String, String, String)],
) {
    let described = expect_ok(
        case,
        call(
            router,
            "DescribeDBClusters",
            &params!["DBClusterIdentifier" => identifier],
        )
        .await,
    );
    let status = text(&described, "Status");
    assert_eq!(
        status, AVAILABLE,
        "case {case:?}: expected the cluster to still report {AVAILABLE:?}, got {status:?}"
    );
    let reported = associated_roles(&described);
    assert_eq!(
        reported,
        expected.to_vec(),
        "case {case:?}: expected the cluster to report the associations {expected:?}, got \
         {reported:?}"
    );
}

/// Every engine row: a mistrusted role is refused the same way on every attempt, before and
/// after an association that holds, and leaves the cluster exactly as it found it — while the
/// role the service may take on is associated on the FIRST call and reported `ACTIVE` from the
/// first read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_trust_verdict_holds_over_every_attempt_a_client_makes() {
    for row in ENGINES {
        let (router, _engine) = emulator();
        let identifier = format!("emu-trust-settled-{}", row.slug);
        cluster_that_is_available(&router, row, &identifier).await;

        // One role per mistrust row, held by IAM exactly as that row states — and, for the row
        // whose ARN names no role at all, an ARN of the modelled form and no `CreateRole`.
        let mut mistrusted: Vec<(&Mistrust, String)> = Vec::new();
        for mistrust in MISTRUSTS {
            let name = format!("{identifier}-{}", mistrust.slug);
            let role_arn = match mistrust.document {
                Some(document) => {
                    role_with_trust_document(&router, &name, document, None).await
                }
                None => format!("arn:aws:iam::{ACCOUNT}:role/{name}"),
            };
            mistrusted.push((mistrust, role_arn));
        }
        let trusted = role_with_trust_document(
            &router,
            &format!("{identifier}-trusted"),
            TRUSTED,
            None,
        )
        .await;
        let also_trusted = role_with_trust_document(
            &router,
            &format!("{identifier}-also-trusted"),
            ALSO_TRUSTED,
            None,
        )
        .await;

        // BEFORE any association: every attempt is the same refusal, and the cluster still
        // reports no association at all.
        for (mistrust, role_arn) in &mistrusted {
            for attempt in 1..=ATTEMPTS {
                let case = format!(
                    "{} with {}, attempt {attempt} of {ATTEMPTS} before any association",
                    row.case, mistrust.case
                );
                expect_the_trust_refusal(&router, &case, &identifier, role_arn, row.feature).await;
                expect_reported(&router, &case, &identifier, &[]).await;
            }
        }

        // The role the service MAY take on is associated on the FIRST call — which is what
        // makes the sentence above usable as "retry": a client that retries only while it
        // stands stops here — and is reported at once with the terminal status.
        let case = format!("{} with a role the service may assume", row.case);
        expect_ok(
            &case,
            add_role(&router, &identifier, &trusted, row.feature).await,
        );
        let mut held = vec![(
            trusted.clone(),
            row.feature.to_string(),
            ACTIVE.to_string(),
        )];
        expect_reported(&router, &case, &identifier, &held).await;

        // AFTER it: the verdict on each mistrusted role is unchanged, and so is everything the
        // cluster reports — the association that holds is neither disturbed nor joined.
        for (mistrust, role_arn) in &mistrusted {
            for attempt in 1..=ATTEMPTS {
                let case = format!(
                    "{} with {}, attempt {attempt} of {ATTEMPTS} after the association",
                    row.case, mistrust.case
                );
                expect_the_trust_refusal(&router, &case, &identifier, role_arn, row.feature).await;
                expect_reported(&router, &case, &identifier, &held).await;
            }
        }

        // And none of those refusals consumed anything or blocked anything: a further role the
        // service may take on is still associated, for the same feature, on its first call.
        let case = format!("{} with a second role the service may assume", row.case);
        expect_ok(
            &case,
            add_role(&router, &identifier, &also_trusted, row.feature).await,
        );
        held.push((
            also_trusted.clone(),
            row.feature.to_string(),
            ACTIVE.to_string(),
        ));
        expect_reported(&router, &case, &identifier, &held).await;
    }
}
