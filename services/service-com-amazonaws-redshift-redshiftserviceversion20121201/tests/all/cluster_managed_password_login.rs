// SPDX-License-Identifier: CC0-1.0

//! A cluster whose ADMIN PASSWORD this service does not hold, on the endpoint it
//! publishes.
//!
//! RULE: the admin login of a cluster created with `ManageMasterPassword` is
//! authenticated against no password at all — the service keeps that credential
//! in a managed secret, so there is nothing on the endpoint for a proof to be
//! compared against and every admin login is refused, whatever it presents —
//! while the temporary credentials `GetClusterCredentials` mints for the same
//! cluster are admitted and run statements, because those this service does
//! hold.
//!
//! The rows span the proofs a client can present for a password the server does
//! not have: none at all, the empty one, and a password of its own choosing.

use crate::cluster_engine_endpoint::{endpoint_of, postgres_login, Transport, MASTER_USER};
use crate::cluster_lifecycle::Emulator;

/// The database the cluster is created with.
const DATABASE: &str = "devdb";

/// RULE: no admin login is admitted on a cluster whose admin password this
/// service does not hold, and a temporary credential for the same cluster still
/// is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_managed_admin_password_admits_no_admin_login() {
    let emulator = Emulator::new();
    let identifier = "managed-password-login";
    let created = emulator
        .call(
            "CreateCluster",
            &[
                ("ClusterIdentifier", identifier),
                ("NodeType", "ra3.xlplus"),
                ("ClusterType", "single-node"),
                ("MasterUsername", MASTER_USER),
                ("DBName", DATABASE),
                // The credentials are Amazon Redshift's to manage, so the create
                // carries no password and this service holds none.
                ("ManageMasterPassword", "true"),
            ],
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case the managed create: expected it to be served, got {} with body {}",
        created.status, created.body
    );
    // Wait for the cluster to publish the endpoint its engine answers on. The
    // loop waits for the CONDITION, not for a span of time.
    let (described, _polls) = emulator
        .poll_until(
            identifier,
            "DescribeClusters",
            &[("ClusterIdentifier", identifier)],
            |answer| answer.text("Address").is_some(),
        )
        .await;
    let (address, port) = endpoint_of(identifier, &described);

    for (case, password) in [
        ("no password at all", ""),
        ("a password of the client's choosing", "Harness-Passw0rd"),
        ("the password another cluster might carry", "Pw9xZqEmulator1"),
    ] {
        let refusal = postgres_login(
            case,
            &emulator,
            &address,
            port,
            Transport::Plaintext,
            MASTER_USER,
            password,
            Some(DATABASE),
        )
        .await
        .err()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the admin login of a cluster whose password this service does \
                 not hold must be refused"
            )
        });
        assert_eq!(
            refusal.code, "28P01",
            "case {case:?}: expected the authentication failure the wire words, got {refusal:?}"
        );
    }

    // The credentials this service DOES hold log on to the same endpoint and run
    // statements there.
    let minted = emulator
        .call(
            "GetClusterCredentials",
            &[
                ("ClusterIdentifier", identifier),
                ("DbUser", MASTER_USER),
                ("DbName", DATABASE),
            ],
        )
        .await;
    assert_eq!(
        minted.status, 200,
        "case the minted credential: expected 200, got {} with body {}",
        minted.status, minted.body
    );
    let user = minted.text("DbUser").unwrap_or_else(|| {
        panic!("case the minted credential: expected a DbUser, got {}", minted.body)
    });
    let password = minted.text("DbPassword").unwrap_or_else(|| {
        panic!(
            "case the minted credential: expected a DbPassword, got {}",
            minted.body
        )
    });
    let mut session = postgres_login(
        "the minted credential",
        &emulator,
        &address,
        port,
        Transport::Plaintext,
        &user,
        &password,
        Some(DATABASE),
    )
    .await
    .unwrap_or_else(|refusal| {
        panic!("case the minted credential: it must be admitted, got {refusal:?}")
    });
    let answered = session.query("SELECT 1").await.unwrap_or_else(|refusal| {
        panic!("case the minted credential: SELECT 1 must run, got {refusal:?}")
    });
    assert_eq!(
        answered.only(),
        Some("1"),
        "case the minted credential: expected the engine to answer the statement, got {answered:?}"
    );
}
