// SPDX-License-Identifier: CC0-1.0

//! The ORDER the tenant-database front door answers a request in: the DB INSTANCE it is
//! addressed at is resolved first.
//!
//! One rule, asserted over a table rather than over one recorded request: an operation
//! addressed at an existing DB instance resolves that instance against state — and answers
//! what the instance itself makes of the call — BEFORE it holds the request's other members
//! to the constraints only their own DOCUMENTATION states, so an identifier that names no DB
//! instance is the modelled `DBInstanceNotFoundFault` (404, `DBInstanceNotFound`) whatever
//! else the request carries, and a parameter complaint is answered only about an instance
//! that is really there. Only the constraints the MODEL states are decided ahead of a
//! lookup; the request walk enforces those.
//!
//! The rows differ along what the rule generalises over: the operation (`CreateTenantDatabase`,
//! `ModifyTenantDatabase`, `DeleteTenantDatabase`), the member whose documented constraint the
//! request breaks (`TenantDBName`, `MasterUsername`, `NewTenantDBName`,
//! `MasterUserSecretKmsKeyId`, `FinalDBSnapshotIdentifier`, `MasterUserPassword`), the kind of
//! breach (a value past a published length bound, a documented reserved word, a malformed
//! identifier, two members that cannot hold together) and the spelling of the identifier that
//! names nothing (`DBInstanceIdentifier` "isn't case-sensitive" and is "stored as a lowercase
//! string", so the sentence names the folded form).
//!
//! Each row is driven against three DB instances, which is what makes the answer an ORDER
//! rather than one status: an identifier nothing holds, a DB instance that holds no tenant
//! database at all (whose own refusal also precedes the member checks), and the
//! container-database instance the parameter complaint is really about.
//!
//! Every call goes over the wire as a real awsQuery form POST through a router carrying this
//! service, exactly as the assembled router mounts it, so the assertions read the XML the
//! emulator answers with.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, optional_text, text};
use crate::lifecycle_poll_loops::poll_until;

/// The instance class every DB instance below is created with; no operation under test reads
/// it.
const INSTANCE_CLASS: &str = "db.m5.large";

/// One of the Oracle container-database engines, which is what makes an instance one that
/// holds tenant databases at all.
const CDB_ENGINE: &str = "oracle-ee-cdb";

/// An engine outside the container-database ones: tenant databases "only appl[y] to RDS for
/// Oracle container database (CDB) engines", so an instance on this engine holds none.
const SINGLE_TENANT_ENGINE: &str = "postgres";

/// The DB instance the parameter complaints are really about.
const CDB_INSTANCE: &str = "emu-torder-cdb";

/// The DB instance that holds no tenant database at all.
const SINGLE_TENANT_INSTANCE: &str = "emu-torder-plain";

/// The tenant database the rows that modify or delete one are addressed at.
const HELD_TENANT: &str = "tenanta";

/// The master user every tenant database below is created with.
const TENANT_MASTER_USERNAME: &str = "tenantadmin";

/// A password the Oracle engine's own `MasterUserPassword` rule accepts.
const SUPPLIED_PASSWORD: &str = "a-strong-password";

/// The wire error code of `DBInstanceNotFoundFault`, as its `awsQueryError` trait declares
/// it.
const DB_INSTANCE_NOT_FOUND: &str = "DBInstanceNotFound";

/// The Query API common code for a value outside the constraints its own member publishes.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The Query API common code for members that cannot hold together.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The query parameters of one call, OWNED, so a row can hold them.
macro_rules! owned_params {
    ($($name:expr => $value:expr),* $(,)?) => {
        params![$($name => $value),*].to_vec()
    };
}

/// The sentence the tenant-database operations answer `DBInstanceNotFoundFault` with: the
/// fixed phrase, then the identifier in the spelling the member resolves in, and no terminal
/// period. Spelled out here so the table pins the wording rather than reading it from the
/// code under test.
fn instance_not_found(identifier: &str) -> String {
    format!("DBInstance not found: {}", identifier.to_ascii_lowercase())
}

/// The sentence a tenant-database operation answers a DB instance that holds no tenant
/// database with, spelled out here for the same reason.
fn operation_unsupported(operation: &str, identifier: &str) -> String {
    format!("The {operation} operation isn't supported for DB instance {identifier}.")
}

/// One row of the table: a request that breaks one documented constraint, and the refusal
/// that constraint earns once the DB instance it is addressed at IS there.
struct Row {
    case: &'static str,
    /// The operation the row calls.
    action: &'static str,
    /// The `TenantDBName` the row names: the tenant database held by the container-database
    /// instance for the rows that modify or delete one, and a name nothing holds for the rows
    /// that create one.
    tenant_db_name: &'static str,
    /// The members beside `DBInstanceIdentifier` and `TenantDBName`, one of which breaks its
    /// own documented constraint.
    extra: Vec<(&'static str, String)>,
    /// The code that breach earns: a value outside what its member accepts, or members that
    /// cannot hold together.
    code: &'static str,
    /// The refusal sentence, where this suite pins it: the two `NewTenantDBName` constraints
    /// are the ones the member itself publishes ("Can't be longer than 8 characters", "Can't
    /// be the string null or any other reserved word"). `None` leaves the wording to the
    /// suite that owns that member, and only the class is asserted here.
    message: Option<&'static str>,
}

/// Every row of the table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a rename one character past the bound NewTenantDBName publishes",
            action: "ModifyTenantDatabase",
            tenant_db_name: HELD_TENANT,
            extra: owned_params!["NewTenantDBName" => "ninechars"],
            code: INVALID_PARAMETER_VALUE,
            message: Some("The parameter NewTenantDBName must contain from 1 to 8 characters."),
        },
        Row {
            case: "a rename far past that bound",
            action: "ModifyTenantDatabase",
            tenant_db_name: HELD_TENANT,
            extra: owned_params!["NewTenantDBName" => "atenantnamenobodywouldpick"],
            code: INVALID_PARAMETER_VALUE,
            message: Some("The parameter NewTenantDBName must contain from 1 to 8 characters."),
        },
        Row {
            case: "a rename to the word NewTenantDBName documents as reserved",
            action: "ModifyTenantDatabase",
            tenant_db_name: HELD_TENANT,
            extra: owned_params!["NewTenantDBName" => "null"],
            code: INVALID_PARAMETER_VALUE,
            message: Some(
                "NewTenantDBName null cannot be used as it is a reserved word used by the engine",
            ),
        },
        Row {
            case: "a modification naming the password and its management at once",
            action: "ModifyTenantDatabase",
            tenant_db_name: HELD_TENANT,
            extra: owned_params![
                "ManageMasterUserPassword" => "true",
                "MasterUserPassword" => SUPPLIED_PASSWORD,
            ],
            code: INVALID_PARAMETER_VALUE,
            message: None,
        },
        Row {
            case: "a create whose TenantDBName is no well-formed identifier",
            action: "CreateTenantDatabase",
            tenant_db_name: "1-bad-tenant",
            extra: owned_params!["MasterUsername" => TENANT_MASTER_USERNAME],
            code: INVALID_PARAMETER_VALUE,
            message: None,
        },
        Row {
            case: "a create whose MasterUsername is outside the class the member publishes",
            action: "CreateTenantDatabase",
            tenant_db_name: "tenantnw",
            extra: owned_params!["MasterUsername" => "1admin-"],
            code: INVALID_PARAMETER_VALUE,
            message: None,
        },
        Row {
            case: "a create naming the password and its management at once",
            action: "CreateTenantDatabase",
            tenant_db_name: "tenantnx",
            extra: owned_params![
                "MasterUsername" => TENANT_MASTER_USERNAME,
                "ManageMasterUserPassword" => "true",
                "MasterUserPassword" => SUPPLIED_PASSWORD,
            ],
            code: INVALID_PARAMETER_VALUE,
            message: None,
        },
        Row {
            case: "a create naming a secret key without the management that would use it",
            action: "CreateTenantDatabase",
            tenant_db_name: "tenantny",
            extra: owned_params![
                "MasterUsername" => TENANT_MASTER_USERNAME,
                "MasterUserSecretKmsKeyId" => "alias/aws/secretsmanager",
            ],
            code: INVALID_PARAMETER_COMBINATION,
            message: None,
        },
        Row {
            case: "a delete whose FinalDBSnapshotIdentifier is no well-formed identifier",
            action: "DeleteTenantDatabase",
            tenant_db_name: HELD_TENANT,
            extra: owned_params!["FinalDBSnapshotIdentifier" => "1-bad-final"],
            code: INVALID_PARAMETER_VALUE,
            message: None,
        },
        Row {
            case: "a delete naming a final snapshot and skipping one at once",
            action: "DeleteTenantDatabase",
            tenant_db_name: HELD_TENANT,
            extra: owned_params![
                "SkipFinalSnapshot" => "true",
                "FinalDBSnapshotIdentifier" => "emu-torder-final",
            ],
            code: INVALID_PARAMETER_COMBINATION,
            message: None,
        },
    ]
}

/// The identifiers that name no DB instance at all, in the two spellings the member resolves
/// in: `DBInstanceIdentifier` "isn't case-sensitive" and is "stored as a lowercase string".
const MISSING_INSTANCES: [&str; 2] = ["emu-torder-ghost", "EMU-TOrder-Ghost-Two"];

/// `CreateDBInstance` followed by a poll loop until the instance reports `available`.
async fn create_available_instance(router: &MultiServiceRouter, identifier: &str, engine: &str) {
    let mut parameters = owned_params![
        "DBInstanceIdentifier" => identifier,
        "Engine" => engine,
        "DBInstanceClass" => INSTANCE_CLASS,
        "MasterUsername" => "dbadmin",
        "MasterUserPassword" => SUPPLIED_PASSWORD,
    ];
    if engine == CDB_ENGINE {
        parameters.push(("MultiTenant", "true".to_string()));
    }
    expect_ok(
        &format!("create DB instance {identifier}"),
        call(router, "CreateDBInstance", &parameters).await,
    );
    let read = params!["DBInstanceIdentifier" => identifier];
    poll_until(
        identifier,
        "the DB instance reaching available",
        || call(router, "DescribeDBInstances", &read),
        |status, body| {
            status == 200 && optional_text(body, "DBInstanceStatus").as_deref() == Some("available")
        },
    )
    .await;
}

/// `CreateTenantDatabase` followed by a poll loop until the tenant database reports
/// `available`.
async fn create_available_tenant(router: &MultiServiceRouter, instance: &str, name: &str) {
    expect_ok(
        &format!("create tenant database {name}"),
        call(
            router,
            "CreateTenantDatabase",
            &params![
                "DBInstanceIdentifier" => instance,
                "TenantDBName" => name,
                "MasterUsername" => TENANT_MASTER_USERNAME,
            ],
        )
        .await,
    );
    let read = params![
        "DBInstanceIdentifier" => instance,
        "TenantDBName" => name,
    ];
    poll_until(
        name,
        "the tenant database reaching available",
        || call(router, "DescribeTenantDatabases", &read),
        |status, body| status == 200 && optional_text(body, "Status").as_deref() == Some("available"),
    )
    .await;
}

/// The instance the parameter complaints are about, the one that holds no tenant database,
/// and the tenant database the modify and delete rows name.
async fn fixture() -> MultiServiceRouter {
    let router = emulator();
    create_available_instance(&router, CDB_INSTANCE, CDB_ENGINE).await;
    create_available_instance(&router, SINGLE_TENANT_INSTANCE, SINGLE_TENANT_ENGINE).await;
    create_available_tenant(&router, CDB_INSTANCE, HELD_TENANT).await;
    router
}

/// One call of a row against `instance`.
async fn drive(router: &MultiServiceRouter, row: &Row, instance: &str) -> (u16, String) {
    let mut parameters = owned_params![
        "DBInstanceIdentifier" => instance,
        "TenantDBName" => row.tenant_db_name,
    ];
    parameters.extend(row.extra.iter().cloned());
    call(router, row.action, &parameters).await
}

#[tokio::test]
async fn a_db_instance_that_names_nothing_is_reported_before_any_documented_parameter_rule() {
    let router = fixture().await;

    for row in rows() {
        for missing in MISSING_INSTANCES {
            let case = format!("{}, against {missing:?}", row.case);
            let body = expect_error(
                &case,
                drive(&router, &row, missing).await,
                404,
                DB_INSTANCE_NOT_FOUND,
            );
            let message = text(&body, "Message");
            let expected = instance_not_found(missing);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
            // The complaint about the member is not what the caller is told: the instance is
            // the thing that could not be found, so no member of the request is named.
            for (member, _) in &row.extra {
                assert!(
                    !message.contains(member),
                    "case {case:?}: the sentence must not name {member:?}, got {message:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_db_instance_that_holds_no_tenant_database_is_reported_before_the_same_rules() {
    let router = fixture().await;

    for row in rows() {
        let case = format!("{}, against an instance that holds none", row.case);
        let body = expect_error(
            &case,
            drive(&router, &row, SINGLE_TENANT_INSTANCE).await,
            400,
            INVALID_PARAMETER_COMBINATION,
        );
        let message = text(&body, "Message");
        let expected = operation_unsupported(row.action, SINGLE_TENANT_INSTANCE);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn the_documented_parameter_rules_are_answered_about_an_instance_that_is_there() {
    let router = fixture().await;

    for row in rows() {
        let case = format!("{}, against the instance it is about", row.case);
        let body = expect_error(
            &case,
            drive(&router, &row, CDB_INSTANCE).await,
            400,
            row.code,
        );
        let message = text(&body, "Message");
        assert_ne!(
            message,
            instance_not_found(CDB_INSTANCE),
            "case {case:?}: an instance that is there is not reported as missing"
        );
        if let Some(expected) = row.message {
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }

    // Every call above was refused, so the tenant database is exactly as it was created: a
    // refusal answered in either order changes nothing.
    let held = expect_ok(
        "the tenant database every refusal left alone",
        call(
            &router,
            "DescribeTenantDatabases",
            &params![
                "DBInstanceIdentifier" => CDB_INSTANCE,
                "TenantDBName" => HELD_TENANT,
            ],
        )
        .await,
    );
    let (name, status) = (text(&held, "TenantDBName"), text(&held, "Status"));
    assert_eq!(
        (name.as_str(), status.as_str()),
        (HELD_TENANT, "available"),
        "expected the tenant database to still be {HELD_TENANT:?} and available, \
         got {name:?} and {status:?}"
    );
}
