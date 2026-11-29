// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CA certificate a DB instance serves while a rotation of it is
//! STAGED, and for what a restart of the instance's engine does with that rotation.
//!
//! Every call goes over the wire through `db_instances::emulator`, as a real awsQuery form
//! POST carrying the SigV4 credential scope the router keys on.
//!
//! The rule under test: a `CACertificateIdentifier` staged by a `ModifyDBInstance` the caller
//! did not ask to apply immediately is applied only by the service's own rotation — the
//! maintenance window the deferral waits for, or the "as soon as possible" application
//! `ApplyImmediately` asks for — and NEVER by a restart of the engine. So `RebootDBInstance`
//! leaves the instance serving the certificate it was issued under and leaves the requested
//! authority in `PendingModifiedValues`, however often it is called, while the settings a
//! restart does put into force are applied by the same reboot ("Some parameter changes can
//! cause an outage and are applied on the next call to RebootDBInstance" — some of them).
//!
//! The rows span what the rule generalises over: WHICH authority is staged (every CA this
//! service publishes other than the one a create issues, read from the service's own
//! catalogue rather than written here), and whether the staged modification carries a setting
//! the restart applies beside it. The number of restarts is spanned too: the rotation is
//! still pending after a second reboot, and lands only when a caller asks for it at once.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    supported_ca_certificate_identifiers, DEFAULT_CA_CERTIFICATE_IDENTIFIER,
    STATUS_TRANSITION_DELAY,
};
use smithy_server_runtime::MultiServiceRouter;
use std::time::{Duration, SystemTime};

use crate::db_instances::{
    call, element_is_empty, emulator, expect_ok, optional_text, subtrees,
};
use crate::pending_modified_values::window_days_ahead;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// How long a poll for a change the clock owes keeps looking before giving up: far longer
/// than the span this service owes a transition in, so a loaded machine still gets there.
/// Nothing is asserted about elapsed time — only that the condition holds in the end.
const POLL_DEADLINE: Duration = Duration::from_secs(30);

/// How often that poll looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The engine, class and storage every instance below is created with.
const ENGINE: &str = "postgres";
const CLASS: &str = "db.t3.micro";
const STORAGE: i32 = 20;

/// The storage a row that stages a second setting beside the rotation asks for — a setting
/// the restart DOES put into force, so one reboot both applies it and leaves the rotation
/// staged.
const GROWN_STORAGE: i32 = 40;

#[tokio::test]
async fn a_reboot_leaves_a_staged_ca_rotation_pending_and_unapplied() {
    let router = emulator();
    for (index, certificate) in rotations().into_iter().enumerate() {
        for (also_grows_storage, suffix) in [(false, "alone"), (true, "with-storage")] {
            let case = format!("rotate to {certificate} {suffix}");
            let identifier = format!("emu-ca-rotate-{index}-{suffix}");
            an_available_instance(&router, &identifier).await;

            // The rotation is STAGED: the instance keeps the authority it was issued under
            // and reports the requested one as pending.
            let mut staged_params: Vec<(&str, String)> = params![
                "DBInstanceIdentifier" => identifier,
                "ApplyImmediately" => false,
                "CACertificateIdentifier" => certificate,
            ]
            .to_vec();
            if also_grows_storage {
                staged_params.push(("AllocatedStorage", GROWN_STORAGE.to_string()));
            }
            let modified = the_instance(
                &case,
                &expect_ok(
                    &case,
                    call(&router, "ModifyDBInstance", &staged_params).await,
                ),
            );
            assert_live_certificate(&case, "the modification's answer", &modified, DEFAULT_CA_CERTIFICATE_IDENTIFIER);
            assert_staged_certificate(&case, "the modification's answer", &modified, &certificate);

            // Two restarts, and the rotation is where it was after each: the engine coming
            // back up installs no certificate.
            for restart in ["the first reboot", "the second reboot"] {
                expect_ok(
                    &case,
                    call(
                        &router,
                        "RebootDBInstance",
                        &params!["DBInstanceIdentifier" => identifier],
                    )
                    .await,
                );
                let settled = poll_instance(
                    &router,
                    &case,
                    &identifier,
                    "the instance available again after the restart",
                    |instance| {
                        optional_text(instance, "DBInstanceStatus").as_deref()
                            == Some("available")
                    },
                )
                .await;
                assert_live_certificate(
                    &case,
                    restart,
                    &settled,
                    DEFAULT_CA_CERTIFICATE_IDENTIFIER,
                );
                assert_staged_certificate(&case, restart, &settled, &certificate);
                // The setting the restart DOES put into force was applied by that same
                // reboot, which is what says the rotation was withheld rather than the whole
                // staged modification left alone.
                let storage = optional_text(&settled, "AllocatedStorage");
                let expected = match also_grows_storage {
                    true => GROWN_STORAGE,
                    false => STORAGE,
                };
                assert_eq!(
                    storage.as_deref(),
                    Some(expected.to_string().as_str()),
                    "case {case:?}: after {restart} the storage a restart applies must read \
                     {expected}, got {storage:?}"
                );
            }

            // And the rotation is not stuck for good: asked for as soon as possible, it
            // lands, and the instance then reports nothing pending.
            expect_ok(
                &case,
                call(
                    &router,
                    "ModifyDBInstance",
                    &params![
                        "DBInstanceIdentifier" => identifier,
                        "ApplyImmediately" => true,
                        "CACertificateIdentifier" => certificate,
                    ],
                )
                .await,
            );
            let rotated = poll_instance(
                &router,
                &case,
                &identifier,
                "the rotation applied with nothing left pending",
                |instance| {
                    optional_text(instance, "DBInstanceStatus").as_deref() == Some("available")
                        && pending(instance).is_none()
                },
            )
            .await;
            assert_live_certificate(&case, "the immediate rotation", &rotated, &certificate);
        }
    }
}

/// RULE: the rotation a reboot withholds is applied by the MAINTENANCE WINDOW the deferral
/// asked for — "changes to the DB instance are applied during the next maintenance window" —
/// so an instance whose window is open serves the staged authority and reports nothing
/// pending, with no reboot called at all.
#[tokio::test]
async fn the_maintenance_window_applies_the_rotation_a_reboot_withholds() {
    let router = emulator();
    let certificate = rotations()
        .into_iter()
        .next()
        .expect("this service publishes an authority other than the default");
    let identifier = "emu-ca-rotate-window";
    let case = format!("rotate to {certificate} in the window");
    expect_ok(
        &case,
        call(
            &router,
            "CreateDBInstance",
            &params![
                "DBInstanceIdentifier" => identifier,
                "Engine" => ENGINE,
                "DBInstanceClass" => CLASS,
                "AllocatedStorage" => STORAGE,
                "MasterUsername" => "pgadmin",
                "MasterUserPassword" => "a-strong-password-1",
                "PreferredMaintenanceWindow" => crate::pending_modified_values::window_that_started(),
            ],
        )
        .await,
    );
    poll_instance(&router, &case, identifier, "available", |instance| {
        optional_text(instance, "DBInstanceStatus").as_deref() == Some("available")
    })
    .await;
    expect_ok(
        &case,
        call(
            &router,
            "ModifyDBInstance",
            &params![
                "DBInstanceIdentifier" => identifier,
                "ApplyImmediately" => false,
                "CACertificateIdentifier" => certificate,
            ],
        )
        .await,
    );
    let settled = poll_instance(
        &router,
        &case,
        identifier,
        "the open window to apply the rotation",
        |instance| {
            optional_text(instance, "DBInstanceStatus").as_deref() == Some("available")
                && pending(instance).is_none()
        },
    )
    .await;
    assert_live_certificate(&case, "the open window", &settled, &certificate);
}

/// The authorities a rotation is driven to: every CA certificate this service publishes other
/// than the one a create issues, read from the service's own catalogue
/// (`DescribeCertificates` / `supported_ca_certificate_identifiers`) so a row is never a
/// value written here.
fn rotations() -> Vec<String> {
    let published = supported_ca_certificate_identifiers();
    let rotations: Vec<String> = published
        .iter()
        .filter(|identifier| identifier.as_str() != DEFAULT_CA_CERTIFICATE_IDENTIFIER)
        .cloned()
        .collect();
    assert!(
        !rotations.is_empty(),
        "a rotation needs an authority other than the default a create issues, published \
         {published:?}"
    );
    rotations
}

/// Create an instance whose maintenance window is days away — so a staged change is not
/// applied by the window while the test runs — and wait until it reports `available`.
async fn an_available_instance(router: &MultiServiceRouter, identifier: &str) {
    assert!(
        STATUS_TRANSITION_DELAY < POLL_DEADLINE,
        "the poll deadline must be generous beside the span a transition is owed in"
    );
    expect_ok(
        identifier,
        call(
            router,
            "CreateDBInstance",
            &params![
                "DBInstanceIdentifier" => identifier,
                "Engine" => ENGINE,
                "DBInstanceClass" => CLASS,
                "AllocatedStorage" => STORAGE,
                "MasterUsername" => "pgadmin",
                "MasterUserPassword" => "a-strong-password-1",
                "PreferredMaintenanceWindow" => window_days_ahead(),
            ],
        )
        .await,
    );
    poll_instance(router, identifier, identifier, "available", |instance| {
        optional_text(instance, "DBInstanceStatus").as_deref() == Some("available")
    })
    .await;
}

/// The effective `CACertificateIdentifier` of `instance` is `expected`.
fn assert_live_certificate(case: &str, leg: &str, instance: &str, expected: &str) {
    let live = optional_text(instance, "CACertificateIdentifier");
    assert_eq!(
        live.as_deref(),
        Some(expected),
        "case {case:?}: at {leg} the effective CACertificateIdentifier must be \
         {expected:?}, got {live:?}"
    );
}

/// `PendingModifiedValues` of `instance` still names `expected` as the requested authority.
fn assert_staged_certificate(case: &str, leg: &str, instance: &str, expected: &str) {
    let staged = pending(instance).unwrap_or_else(|| {
        panic!("case {case:?}: at {leg} the rotation must still be pending, got {instance}")
    });
    let reported = optional_text(&staged, "CACertificateIdentifier");
    assert_eq!(
        reported.as_deref(),
        Some(expected),
        "case {case:?}: at {leg} the pending CACertificateIdentifier must be {expected:?}, \
         got {reported:?}"
    );
}

/// What `instance` reports as pending, or `None` when it reports no pending change.
///
/// The element itself is reported on every instance envelope — "specific changes are
/// identified by subelements", and an instance with nothing pending carries it with no
/// subelement inside — so an EMPTY element is what "nothing is pending" reads as here.
fn pending(instance: &str) -> Option<String> {
    subtrees(instance, "PendingModifiedValues")
        .into_iter()
        .find(|reported| !element_is_empty(reported, "PendingModifiedValues"))
}

/// The one `<DBInstance>` of a response body.
fn the_instance(case: &str, body: &str) -> String {
    let found = subtrees(body, "DBInstance");
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one DBInstance, got {found:?}"
    );
    found.into_iter().next().expect("checked just above")
}

/// The one `<DBInstance>` `DescribeDBInstances` reports for `identifier`.
async fn describe(router: &MultiServiceRouter, case: &str, identifier: &str) -> String {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeDBInstances",
            &params!["DBInstanceIdentifier" => identifier],
        )
        .await,
    );
    the_instance(case, &body)
}

/// Read the instance until `holds` is true of it, and hand that read back.
///
/// The CONDITION is what is waited for, looked for again until a deadline far longer than
/// the span this service owes a transition in; nothing is asserted about how long it took.
async fn poll_instance(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    looking_for: &str,
    holds: impl Fn(&str) -> bool,
) -> String {
    let deadline = SystemTime::now() + POLL_DEADLINE;
    loop {
        let instance = describe(router, case, identifier).await;
        if holds(&instance) {
            return instance;
        }
        assert!(
            SystemTime::now() < deadline,
            "case {case:?}: expected {looking_for}, last read {instance}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}
