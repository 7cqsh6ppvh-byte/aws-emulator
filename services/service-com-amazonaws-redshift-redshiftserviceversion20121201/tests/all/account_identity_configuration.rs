// SPDX-License-Identifier: CC0-1.0

//! The identity federation settings of the ACCOUNT and of each CLUSTER, end to
//! end over the awsQuery wire.
//!
//! The rule under test: an account-level identity setting is the default for
//! every provisioned cluster of the Region that does not override it
//! (`smithy_query(query="doc", shape="AccountIdentityConfiguration")`), and a
//! cluster reports each half of its configuration with `Inherited` saying whether
//! the value is the account's — "if `false`, the account-level setting is
//! overridden for this cluster" (`smithy_query(query="doc",
//! shape="IdentityFederationSetting", member="Inherited")`). So:
//!
//! * `ModifyAccountAttributes` replaces the settings it names and leaves the ones
//!   it does not, and `DescribeAccountAttributes` reports what the account now
//!   carries;
//! * a cluster write that names a setting makes it that cluster's own, one that
//!   asks for it to be inherited hands it back to the account, and one that says
//!   nothing about it leaves it as it stands;
//! * an account change moves every cluster that inherits the setting it changed
//!   and no cluster that overrides it.
//!
//! Each test asserts over a TABLE whose rows differ along what the rule
//! generalises over: which modelled federation mode is asked for, how many system
//! roles are named, which half of the configuration a request speaks about, and
//! whether the value is the cluster's own or the account's.

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;

use crate::cluster_lifecycle::{all_text, element_blocks, Answer, Emulator, HARNESS_MASTER_PASSWORD};

/// Every value `Cluster`'s and the account's federation mode can take, from the
/// model's own enumerated type (`smithy_query(query="shape",
/// shape="IdentityFederationValue")` — `DEFAULT`, `FEDERATED`,
/// `FEDERATED_WITH_GROUPS`).
const MODES: [&str; 3] = ["DEFAULT", "FEDERATED", "FEDERATED_WITH_GROUPS"];

/// System-defined role names a request names, each inside the length the model
/// allows one (`smithy_query(query="shape", shape="SystemRoleName")` — 1 to 64
/// characters).
const ROLES: [&str; 3] = ["sys:monitor", "sys:operator", "sys:dba"];

/// The node type every cluster in this suite is created with, one of the types
/// `DescribeOrderableClusterOptions` offers.
const NODE_TYPE: &str = "ra3.xlplus";

/// How many system-defined roles a request may name, published by the model:
/// `smithy_query(query="shape", shape="SystemRoleNameList")` declares
/// `@length(min: 0, max: 20)` on the list.
const MAX_ROLES: usize = 20;

/// How long one role NAME may be, from the same place: that list's member
/// targets `SystemRoleName`, which declares `@length(min: 1, max: 64)`.
const MAX_ROLE_NAME: usize = 64;

/// The code this service names a refusal of a request's input with.
const INPUT_REFUSAL_CODE: &str = "ValidationError";

/// One answer's identity configuration, as the wire carries it.
#[derive(Debug, PartialEq, Eq)]
struct Reported {
    /// `IdentityFederation$Mode`.
    mode: Option<String>,
    /// `IdentityFederation$Inherited`, which the ACCOUNT's own shape has no
    /// member for, so it is `None` on an account answer.
    mode_inherited: Option<String>,
    /// Every `SystemRolesFederation$Roles` entry, in answer order.
    roles: Vec<String>,
    /// `SystemRolesFederation$Inherited`, `None` on an account answer.
    roles_inherited: Option<String>,
}

/// The identity configuration `answer` reports, read out of the first
/// `<IdentityConfiguration>` element of the body.
fn reported(case: &str, answer: &Answer) -> Reported {
    assert_eq!(
        answer.status, 200,
        "case {case}: expected the answer served, got {} with body {}",
        answer.status, answer.body
    );
    let block = element_blocks(&answer.body, "IdentityConfiguration")
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            panic!(
                "case {case}: expected the answer to carry an <IdentityConfiguration>, got body {}",
                answer.body
            )
        });
    let federation = element_blocks(&block, "IdentityFederation")
        .into_iter()
        .next()
        .unwrap_or_default();
    let system_roles = element_blocks(&block, "SystemRolesFederation")
        .into_iter()
        .next()
        .unwrap_or_default();
    Reported {
        mode: all_text(&federation, "Mode").into_iter().next(),
        mode_inherited: all_text(&federation, "Inherited").into_iter().next(),
        roles: all_text(&system_roles, "SystemRoleName"),
        roles_inherited: all_text(&system_roles, "Inherited").into_iter().next(),
    }
}

/// What a CLUSTER answer is expected to report: the value in force for each half
/// and whether that half is the account's.
fn cluster_expectation(
    mode: &str,
    mode_inherited: bool,
    roles: &[&str],
    roles_inherited: bool,
) -> Reported {
    Reported {
        mode: Some(mode.to_string()),
        mode_inherited: Some(mode_inherited.to_string()),
        roles: roles.iter().map(|role| (*role).to_string()).collect(),
        roles_inherited: Some(roles_inherited.to_string()),
    }
}

/// What an ACCOUNT answer is expected to report, which carries no `Inherited`:
/// the account IS where an inherited setting comes from.
fn account_expectation(mode: &str, roles: &[&str]) -> Reported {
    Reported {
        mode: Some(mode.to_string()),
        mode_inherited: None,
        roles: roles.iter().map(|role| (*role).to_string()).collect(),
        roles_inherited: None,
    }
}

/// The awsQuery parameters that carry an `IdentityConfiguration` under `prefix`:
/// the federation mode, whether that half is asked to be inherited, the system
/// roles, and whether THAT half is asked to be inherited. A half nothing is said
/// about contributes no parameter.
///
/// `Roles`'s member carries `xmlName: SystemRoleName`
/// (`smithy_query(query="shape", shape="SystemRoleNameList")`), which is the
/// element name the awsQuery encoding of a list entry uses.
fn identity_params(
    mode: Option<&str>,
    mode_inherited: Option<bool>,
    roles: Option<&[&str]>,
    roles_inherited: Option<bool>,
) -> Vec<(String, String)> {
    let mut params = Vec::new();
    if let Some(mode) = mode {
        params.push((
            "IdentityConfiguration.IdentityFederation.Mode".to_string(),
            mode.to_string(),
        ));
    }
    if let Some(inherited) = mode_inherited {
        params.push((
            "IdentityConfiguration.IdentityFederation.Inherited".to_string(),
            inherited.to_string(),
        ));
    }
    for (index, role) in roles.unwrap_or_default().iter().enumerate() {
        params.push((
            format!(
                "IdentityConfiguration.SystemRolesFederation.Roles.SystemRoleName.{}",
                index + 1
            ),
            (*role).to_string(),
        ));
    }
    if let Some(inherited) = roles_inherited {
        params.push((
            "IdentityConfiguration.SystemRolesFederation.Inherited".to_string(),
            inherited.to_string(),
        ));
    }
    params
}

/// The ACCOUNT-level encoding of the same configuration: the account's shapes
/// carry no `Inherited` member, so only the values travel.
fn account_params(mode: Option<&str>, roles: Option<&[&str]>) -> Vec<(String, String)> {
    identity_params(mode, None, roles, None)
}

/// Call `action` with these owned parameters.
async fn call(emulator: &Emulator, action: &str, params: &[(String, String)]) -> Answer {
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    emulator.call(action, &borrowed).await
}

/// Create a cluster whose request carries exactly these identity parameters.
async fn create(emulator: &Emulator, identifier: &str, identity: &[(String, String)]) -> Answer {
    let mut params: Vec<(String, String)> = vec![
        ("ClusterIdentifier".to_string(), identifier.to_string()),
        ("NodeType".to_string(), NODE_TYPE.to_string()),
        ("MasterUsername".to_string(), "admin".to_string()),
        (
            "MasterUserPassword".to_string(),
            HARNESS_MASTER_PASSWORD.to_string(),
        ),
    ];
    params.extend(identity.iter().cloned());
    call(emulator, "CreateCluster", &params).await
}

/// This cluster as `DescribeClusters` reports it.
async fn read(emulator: &Emulator, identifier: &str) -> Answer {
    emulator
        .call("DescribeClusters", &[("ClusterIdentifier", identifier)])
        .await
}

/// The account's configuration as `DescribeAccountAttributes` reports it.
async fn read_account(emulator: &Emulator) -> Answer {
    emulator.call("DescribeAccountAttributes", &[]).await
}

/// `ModifyAccountAttributes` replaces the settings a request names, leaves the
/// ones it does not, and the account read reports exactly what the write left.
#[tokio::test]
async fn a_write_sets_the_accounts_identity_settings_and_a_read_reports_them() {
    let emulator = Emulator::new();

    // The account has a configuration before anything has written one: the
    // documented default mode and no system-defined role, read from the service's
    // own rule rather than written out here.
    let default = state::default_account_identity_configuration();
    let default_mode = state::account_identity_federation_mode(&default);
    assert_eq!(
        reported("the untouched account", &read_account(&emulator).await),
        account_expectation(&default_mode, &[]),
        "case the untouched account: expected the documented default configuration"
    );

    // Rows differ along what the rule generalises over: which half the request
    // speaks about, which modelled mode it names, and how many roles it carries —
    // each row's expectation being the settings the account carries AFTER it.
    type Row<'a> = (&'a str, Vec<(String, String)>, &'a str, Vec<&'a str>);
    let mut rows: Vec<Row> = vec![
        (
            "the federation mode alone",
            account_params(Some(MODES[1]), None),
            MODES[1],
            Vec::new(),
        ),
        (
            "one system role alone",
            account_params(None, Some(&ROLES[..1])),
            MODES[1],
            ROLES[..1].to_vec(),
        ),
        (
            "both halves at once",
            account_params(Some(MODES[2]), Some(&ROLES)),
            MODES[2],
            ROLES.to_vec(),
        ),
        (
            "neither half",
            Vec::new(),
            MODES[2],
            ROLES.to_vec(),
        ),
        (
            "a shorter role list, which replaces the one held",
            account_params(None, Some(&ROLES[2..])),
            MODES[2],
            ROLES[2..].to_vec(),
        ),
    ];
    // One row per modelled mode, so every value of the enumerated type is asked
    // for and reported back.
    for mode in MODES {
        rows.push((
            "a modelled mode",
            account_params(Some(mode), None),
            mode,
            ROLES[2..].to_vec(),
        ));
    }

    for (case, params, mode, roles) in rows {
        let expected = account_expectation(mode, &roles);
        let answer = call(&emulator, "ModifyAccountAttributes", &params).await;
        let got = reported(case, &answer);
        assert_eq!(
            got, expected,
            "case {case:?}: expected the write to answer with {expected:?}, got {got:?} from body {}",
            answer.body
        );

        // The read reports what the write persisted: one account configuration,
        // one answer to this question.
        let answer = read_account(&emulator).await;
        let got = reported(case, &answer);
        assert_eq!(
            got, expected,
            "case {case:?}: expected the read to report {expected:?}, got {got:?} from body {}",
            answer.body
        );
    }
}

/// A cluster inherits each half of the account's configuration unless its create
/// overrides that half — and an account change afterwards moves the halves that
/// are inherited and no half that is not.
#[tokio::test]
async fn a_cluster_inherits_the_accounts_settings_unless_it_overrides_them() {
    let emulator = Emulator::new();

    // The account the clusters below are created under.
    let configured = call(
        &emulator,
        "ModifyAccountAttributes",
        &account_params(Some(MODES[1]), Some(&ROLES[..1])),
    )
    .await;
    assert_eq!(
        reported("the account the clusters inherit from", &configured),
        account_expectation(MODES[1], &ROLES[..1]),
        "case the account the clusters inherit from: expected the write to take"
    );

    // One row per way a create can speak about the configuration: not at all,
    // one half, the other half, and both.
    type Row<'a> = (&'a str, &'a str, Vec<(String, String)>, Reported, Reported);
    let rows: Vec<Row> = vec![
        (
            "a create that names no identity configuration",
            "identity-inheriting-cluster",
            Vec::new(),
            cluster_expectation(MODES[1], true, &ROLES[..1], true),
            // After the account moves to the third mode and the other roles.
            cluster_expectation(MODES[2], true, &ROLES[1..], true),
        ),
        (
            "a create that overrides the federation mode",
            "identity-mode-cluster",
            identity_params(Some(MODES[0]), None, None, None),
            cluster_expectation(MODES[0], false, &ROLES[..1], true),
            cluster_expectation(MODES[0], false, &ROLES[1..], true),
        ),
        (
            "a create that overrides the system roles",
            "identity-roles-cluster",
            identity_params(None, None, Some(&ROLES[..2]), None),
            cluster_expectation(MODES[1], true, &ROLES[..2], false),
            cluster_expectation(MODES[2], true, &ROLES[..2], false),
        ),
        (
            "a create that overrides both halves",
            "identity-both-cluster",
            identity_params(Some(MODES[0]), None, Some(&ROLES[2..]), None),
            cluster_expectation(MODES[0], false, &ROLES[2..], false),
            cluster_expectation(MODES[0], false, &ROLES[2..], false),
        ),
    ];

    for (case, identifier, identity, expected, _) in &rows {
        let created = create(&emulator, identifier, identity).await;
        let got = reported(case, &created);
        assert_eq!(
            &got, expected,
            "case {case:?}: expected the create answer to report {expected:?}, got {got:?} from \
             body {}",
            created.body
        );

        let answer = read(&emulator, identifier).await;
        let got = reported(case, &answer);
        assert_eq!(
            &got, expected,
            "case {case:?}: expected the read to report {expected:?}, got {got:?} from body {}",
            answer.body
        );
    }

    // The account moves both halves; every cluster that inherits a half follows,
    // and every cluster that overrode one keeps its own.
    let moved = call(
        &emulator,
        "ModifyAccountAttributes",
        &account_params(Some(MODES[2]), Some(&ROLES[1..])),
    )
    .await;
    assert_eq!(
        reported("the account moving", &moved),
        account_expectation(MODES[2], &ROLES[1..]),
        "case the account moving: expected the write to take"
    );

    for (case, identifier, _, _, expected) in &rows {
        let answer = read(&emulator, identifier).await;
        let got = reported(case, &answer);
        assert_eq!(
            &got, expected,
            "case {case:?} after the account moved: expected {expected:?}, got {got:?} from body {}",
            answer.body
        );
    }
}

/// A `ModifyCluster` overrides a half, leaves a half it says nothing about, and
/// hands a half back to the account when the request asks for it to be inherited.
#[tokio::test]
async fn a_modify_overrides_a_setting_and_hands_it_back_to_the_account() {
    let emulator = Emulator::new();
    let identifier = "identity-modified-cluster";

    call(
        &emulator,
        "ModifyAccountAttributes",
        &account_params(Some(MODES[1]), Some(&ROLES[..1])),
    )
    .await;
    let created = create(&emulator, identifier, &Vec::new()).await;
    assert_eq!(
        reported("the created cluster", &created),
        cluster_expectation(MODES[1], true, &ROLES[..1], true),
        "case the created cluster: expected both halves inherited from the account"
    );
    // `ModifyCluster` takes no configuration change from a cluster the service is
    // still working on, so the rows wait for the CONDITION that it is serving.
    emulator
        .poll_until(
            "the cluster coming up",
            "DescribeClusters",
            &[("ClusterIdentifier", identifier)],
            |answer| answer.text("ClusterStatus").as_deref() == Some(state::STATUS_AVAILABLE),
        )
        .await;

    // One row per way a modify can speak about the configuration, each row's
    // expectation being what the cluster reports afterwards.
    type Row<'a> = (&'a str, Vec<(String, String)>, Reported);
    let rows: Vec<Row> = vec![
        (
            "a modify that overrides the federation mode",
            identity_params(Some(MODES[2]), None, None, None),
            cluster_expectation(MODES[2], false, &ROLES[..1], true),
        ),
        (
            "a modify that says nothing about the configuration",
            Vec::new(),
            cluster_expectation(MODES[2], false, &ROLES[..1], true),
        ),
        (
            "a modify that overrides the system roles as well",
            identity_params(None, None, Some(&ROLES[1..]), None),
            cluster_expectation(MODES[2], false, &ROLES[1..], false),
        ),
        (
            "a modify that hands the mode back to the account",
            identity_params(None, Some(true), None, None),
            cluster_expectation(MODES[1], true, &ROLES[1..], false),
        ),
        (
            "a modify that hands the roles back as well",
            identity_params(None, None, None, Some(true)),
            cluster_expectation(MODES[1], true, &ROLES[..1], true),
        ),
    ];

    for (case, identity, expected) in &rows {
        let mut params: Vec<(String, String)> = vec![
            ("ClusterIdentifier".to_string(), identifier.to_string()),
            ("AllowVersionUpgrade".to_string(), "true".to_string()),
        ];
        params.extend(identity.iter().cloned());
        let answer = call(&emulator, "ModifyCluster", &params).await;
        let got = reported(case, &answer);
        assert_eq!(
            &got, expected,
            "case {case:?}: expected the modify answer to report {expected:?}, got {got:?} from \
             body {}",
            answer.body
        );

        let answer = read(&emulator, identifier).await;
        let got = reported(case, &answer);
        assert_eq!(
            &got, expected,
            "case {case:?}: expected the read to report {expected:?}, got {got:?} from body {}",
            answer.body
        );
    }

    // An account change still reaches the cluster once both halves are inherited
    // again, which is what handing them back means.
    let moved = call(
        &emulator,
        "ModifyAccountAttributes",
        &account_params(Some(MODES[0]), Some(&ROLES[2..])),
    )
    .await;
    assert_eq!(
        reported("the account moving", &moved),
        account_expectation(MODES[0], &ROLES[2..]),
        "case the account moving: expected the write to take"
    );
    let answer = read(&emulator, identifier).await;
    let got = reported("the cluster after the account moved", &answer);
    let expected = cluster_expectation(MODES[0], true, &ROLES[2..], true);
    assert_eq!(
        got, expected,
        "case the cluster after the account moved: expected {expected:?}, got {got:?} from body {}",
        answer.body
    );
}

/// A restored cluster reports the configuration too: the account's, except for
/// the half the restore request overrides.
#[tokio::test]
async fn a_restored_cluster_reports_the_configuration_from_its_own_request() {
    let emulator = Emulator::new();
    let source = "identity-restore-source";
    let snapshot = "identity-restore-snapshot";

    call(
        &emulator,
        "ModifyAccountAttributes",
        &account_params(Some(MODES[1]), Some(&ROLES[..1])),
    )
    .await;
    let created = create(&emulator, source, &Vec::new()).await;
    assert_eq!(
        created.status, 200,
        "case the source cluster: expected 200, got {} with body {}",
        created.status, created.body
    );
    emulator
        .poll_until(
            "the source cluster coming up",
            "DescribeClusters",
            &[("ClusterIdentifier", source)],
            |answer| answer.text("ClusterStatus").as_deref() == Some(state::STATUS_AVAILABLE),
        )
        .await;
    let taken = emulator
        .call(
            "CreateClusterSnapshot",
            &[
                ("SnapshotIdentifier", snapshot),
                ("ClusterIdentifier", source),
            ],
        )
        .await;
    assert_eq!(
        taken.status, 200,
        "case the snapshot of the source cluster: expected 200, got {} with body {}",
        taken.status, taken.body
    );
    // Only a snapshot the clock has already made available holds a cluster to
    // rebuild; the wait is on that condition, not on a span.
    emulator
        .poll_until(
            "the snapshot being taken",
            "DescribeClusterSnapshots",
            &[("SnapshotIdentifier", snapshot)],
            |answer| answer.text("Status").as_deref() == Some(state::STATUS_AVAILABLE),
        )
        .await;

    // One row per way the restore can speak about the configuration.
    type Row<'a> = (&'a str, &'a str, Vec<(String, String)>, Reported);
    let rows: Vec<Row> = vec![
        (
            "a restore that names no identity configuration",
            "identity-restored-silent",
            Vec::new(),
            cluster_expectation(MODES[1], true, &ROLES[..1], true),
        ),
        (
            "a restore that overrides both halves",
            "identity-restored-overridden",
            identity_params(Some(MODES[0]), None, Some(&ROLES[1..]), None),
            cluster_expectation(MODES[0], false, &ROLES[1..], false),
        ),
    ];

    for (case, target, identity, expected) in &rows {
        let mut params: Vec<(String, String)> = vec![
            ("ClusterIdentifier".to_string(), (*target).to_string()),
            ("SnapshotIdentifier".to_string(), snapshot.to_string()),
        ];
        params.extend(identity.iter().cloned());
        let answer = call(&emulator, "RestoreFromClusterSnapshot", &params).await;
        let got = reported(case, &answer);
        assert_eq!(
            &got, expected,
            "case {case:?}: expected the restore answer to report {expected:?}, got {got:?} from \
             body {}",
            answer.body
        );

        let answer = read(&emulator, target).await;
        let got = reported(case, &answer);
        assert_eq!(
            &got, expected,
            "case {case:?}: expected the read to report {expected:?}, got {got:?} from body {}",
            answer.body
        );
    }
}

/// `n` distinct role names, each `length` characters long: the list a bounds row
/// sends.
fn roles_of(n: usize, length: usize) -> Vec<String> {
    (0..n)
        .map(|index| {
            let mut name = format!("sys:role{index}");
            name.truncate(length);
            while name.len() < length {
                name.push('x');
            }
            name
        })
        .collect()
}

/// What the account stores is bounded by the model: a request naming more roles
/// than the list admits, or a name outside the length one admits, is REFUSED and
/// leaves the account exactly as it was.
///
/// Both bounds are the model's ([`MAX_ROLES`], [`MAX_ROLE_NAME`]), so the rows
/// are each published bound and one past it.
#[tokio::test]
async fn the_role_list_the_account_stores_is_held_to_the_published_bounds() {
    let emulator = Emulator::new();

    // Rows: the longest admitted list and one entry past it, the longest
    // admitted name and one character past it, and the shortest name one
    // character short of admitted.
    let rows: Vec<(&str, Vec<String>, bool)> = vec![
        (
            "as many roles as the list admits",
            roles_of(MAX_ROLES, 11),
            true,
        ),
        (
            "one role more than the list admits",
            roles_of(MAX_ROLES + 1, 11),
            false,
        ),
        (
            "a name as long as one may be",
            roles_of(1, MAX_ROLE_NAME),
            true,
        ),
        (
            "a name one character too long",
            roles_of(1, MAX_ROLE_NAME + 1),
            false,
        ),
        ("an empty name", vec![String::new()], false),
    ];

    for (case, roles, admitted) in rows {
        let before = reported(case, &read_account(&emulator).await);
        let borrowed: Vec<&str> = roles.iter().map(String::as_str).collect();
        let answer = call(
            &emulator,
            "ModifyAccountAttributes",
            &account_params(None, Some(&borrowed)),
        )
        .await;

        if admitted {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the write served, got {} with body {}",
                answer.status, answer.body
            );
            let got = reported(case, &answer);
            assert_eq!(
                got.roles, roles,
                "case {case:?}: expected the account to hold {roles:?}, got {:?} from body {}",
                got.roles, answer.body
            );
            continue;
        }

        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected the request refused with 400, got {} with body {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code().as_deref(),
            Some(INPUT_REFUSAL_CODE),
            "case {case:?}: expected the input-refusal code, got {:?} from body {}",
            answer.error_code(),
            answer.body
        );
        // A refused request writes nothing: the account carries exactly what it
        // did before it.
        let after = reported(case, &read_account(&emulator).await);
        assert_eq!(
            after, before,
            "case {case:?}: expected the refused request to leave {before:?}, got {after:?}"
        );
    }
}
