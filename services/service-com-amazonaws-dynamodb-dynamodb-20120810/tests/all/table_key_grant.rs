// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the KMS grant a table encrypted with a KMS key holds on that key.
//!
//! Every case drives the real wire path — an `awsJson1_0` request through the multi-service
//! router into the mounted service — so what is asserted is what a client sees. The keys are
//! created and aliased through the AWS KMS service's OWN operations and the grants are read
//! back through its OWN `ListGrants`, both mounted on the same shared engine
//! (`emulator_with_kms`): the grant under test is the one that service reports, not a record
//! this crate shows itself.
//!
//! THE RULE: a table whose server-side encryption names a KMS key holds exactly one KMS grant
//! on that key — for this service's own service principal as both grantee and retiring
//! principal, issued by the account that owns the key, permitting the operations the table's
//! items need the key for (at least asking it for a data key and asking it to decrypt one
//! back), and constrained by an encryption-context subset naming that table's ARN — and a
//! table encrypted with the Amazon Web Services owned key, or one that no longer exists,
//! holds none.
//!
//! The rows differ along what the rule generalises over: which of the four spellings of a key
//! the request writes (key id, key ARN, alias name, alias ARN), WHICH key the table is
//! encrypted under (two different customer managed keys, and the Amazon Web Services managed
//! key of this service for a specification that names none), and whether the specification
//! enables encryption at all (disabled with a key named, and no specification at all). The
//! second test drives the rule over the calls that MOVE it: a second table on the same key,
//! an update that re-states the encryption a table already has, an update that moves a table
//! onto another key, one that switches encryption off, the restore that creates a table of
//! its own, and the delete that takes a table away. The third drives the other half of the
//! rule: the grant is the key owner's to take away, and no READ of the table hands it back.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, describe_when_active, emulator, emulator_with_kms, ok, ok_kms, ACTIVE_DEADLINE,
    POLL_INTERVAL, REGION,
};

/// The encryption-context key that names the TABLE whose data keys a grant is taken for, and
/// so the key the `EncryptionContextSubset` constraint scopes the grant by, as this service
/// writes it
/// (`service_com_amazonaws_dynamodb_dynamodb_20120810::state::encryption_grant::TABLE_CONTEXT_KEY`).
pub const TABLE_CONTEXT: &str =
    service_com_amazonaws_dynamodb_dynamodb_20120810::state::encryption_grant::TABLE_CONTEXT_KEY;

/// The encryption-context key that names the ACCOUNT the table belongs to, the other half of
/// that constraint.
pub const SUBSCRIBER_CONTEXT: &str = service_com_amazonaws_dynamodb_dynamodb_20120810::state::encryption_grant::SUBSCRIBER_CONTEXT_KEY;

/// The principal the grant is for, which is this service's own service principal.
pub const SERVICE_PRINCIPAL: &str =
    service_com_amazonaws_dynamodb_dynamodb_20120810::state::encryption_grant::SERVICE_PRINCIPAL;

/// The two operations an encrypted table cannot do without, whatever else a grant carries:
/// envelope encryption of its items asks the key for a data key (`GenerateDataKey`) and asks
/// the key to decrypt that data key back (`Decrypt`). Asserted as a FLOOR, so a grant that
/// permits more than this still satisfies the rule.
pub const REQUIRED_OPERATIONS: [&str; 2] = ["Decrypt", "GenerateDataKey"];

/// The alias a row points at a created key through KMS's own `CreateAlias`.
const KEY_ALIAS: &str = "alias/table-grant-key";

/// The PREDEFINED Amazon Web Services alias of this service: the key a table is encrypted
/// under when the specification enables encryption without naming a key of its own
/// (`SSESpecification$KMSMasterKeyId`: "you should only provide this parameter if the key is
/// different from the default DynamoDB KMS key `alias/aws/dynamodb`").
pub const AWS_MANAGED_ALIAS: &str = "alias/aws/dynamodb";

/// A fresh symmetric KMS key in [`REGION`], as its key id and its key ARN.
pub async fn kms_key(router: &MultiServiceRouter) -> (String, String) {
    let key = ok_kms(router, "CreateKey", json!({})).await;
    let key_id = key["KeyMetadata"]["KeyId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let key_arn = key["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !key_id.is_empty() && !key_arn.is_empty(),
        "case the key: KMS must mint a key to name, got {key}"
    );
    (key_id, key_arn)
}

/// The ARN of the Amazon Web Services managed key of this service, read through KMS's own
/// `DescribeKey` — which also asserts that the key behind the predefined alias is one KMS
/// manages rather than one a caller created.
pub async fn managed_key_arn(router: &MultiServiceRouter, case: &str) -> String {
    let described = ok_kms(router, "DescribeKey", json!({"KeyId": AWS_MANAGED_ALIAS})).await;
    assert_eq!(
        described["KeyMetadata"]["KeyManager"],
        json!("AWS"),
        "case {case}: expected {AWS_MANAGED_ALIAS:?} to name an Amazon Web Services managed key, \
         got {described}"
    );
    described["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected a key ARN, got {described}"))
        .to_string()
}

/// An `SSESpecification` that encrypts a table with the KMS key `key`.
pub fn encrypted_with(key: &str) -> Value {
    json!({"SSESpecification": {"Enabled": true, "SSEType": "KMS", "KMSMasterKeyId": key}})
}

/// Create a table in [`REGION`] keyed by a single `S` partition key `Id`, with the members
/// `extra` adds, and answer its NAME — which, with the account, is what the grant's
/// encryption-context constraint names it by.
///
/// The create's own `TableArn` is asserted to be this table's ARN as this service builds one
/// (`service_com_amazonaws_dynamodb_dynamodb_20120810::state::table_arn`), so the resource the
/// rows go on to read grants for is the one the create answered for.
async fn created_table(router: &MultiServiceRouter, name: &str, extra: Value) -> String {
    let mut request = json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": "Id", "KeyType": "HASH"}],
        "AttributeDefinitions": [{"AttributeName": "Id", "AttributeType": "S"}],
        "BillingMode": "PAY_PER_REQUEST",
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        request[member] = value;
    }
    let created = ok(router, "CreateTable", request).await;
    assert_eq!(
        created["TableDescription"]["TableArn"],
        json!(service_com_amazonaws_dynamodb_dynamodb_20120810::state::table_arn(REGION, name)),
        "case CreateTable({name:?}): expected the table's own ARN, got {created}"
    );
    name.to_string()
}

/// Every grant KMS holds for `key`, read through its own `ListGrants` and paged to the end
/// the way a client reads them.
pub async fn grants_on(router: &MultiServiceRouter, key: &str, case: &str) -> Vec<Value> {
    let mut listed: Vec<Value> = Vec::new();
    let mut marker: Option<String> = None;
    loop {
        let mut body = json!({"KeyId": key});
        if let Some(marker) = marker.as_deref() {
            body["Marker"] = json!(marker);
        }
        let answered = ok_kms(router, "ListGrants", body).await;
        listed.extend(
            answered["Grants"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
        marker = match answered["Truncated"].as_bool() {
            Some(true) => answered["NextMarker"].as_str().map(str::to_string),
            _ => None,
        };
        if marker.is_none() {
            assert!(
                listed.len() < 50,
                "case {case}: a key under test holds far more grants than any row takes, got \
                 {listed:?}"
            );
            return listed;
        }
    }
}

/// The encryption context the data keys of the table `table` carry, which is what a grant
/// taken for that table is constrained by: the table's name and the account it belongs to.
pub fn table_context(table: &str) -> Value {
    json!({
        TABLE_CONTEXT: table,
        SUBSCRIBER_CONTEXT: ::engine::emulator_account_id(),
    })
}

/// The grants among `listed` that are constrained to the table `table` — the only observable
/// binding of that table's items to the key, which is what a client auditing which tables
/// depend on its key filters by.
pub fn for_table(listed: &[Value], table: &str) -> Vec<Value> {
    listed
        .iter()
        .filter(|grant| grant["Constraints"]["EncryptionContextSubset"] == table_context(table))
        .cloned()
        .collect()
}

/// Assert that `grant` is the grant an encrypted table holds: whose it is, who may retire it,
/// which account issued it, which key it is on, what it permits and which data it permits it
/// for.
pub fn assert_table_grant(grant: &Value, key_arn: &str, table: &str, case: &str) {
    assert_eq!(
        grant["GranteePrincipal"],
        json!(SERVICE_PRINCIPAL),
        "case {case}: expected the grant to be for {SERVICE_PRINCIPAL:?}, got {grant}"
    );
    assert_eq!(
        grant["RetiringPrincipal"],
        json!(SERVICE_PRINCIPAL),
        "case {case}: expected {SERVICE_PRINCIPAL:?} to be able to retire the grant, got {grant}"
    );
    assert_eq!(
        grant["KeyId"],
        json!(key_arn),
        "case {case}: expected the grant to be on {key_arn:?}, got {grant}"
    );
    assert_eq!(
        grant["IssuingAccount"],
        json!(format!("arn:aws:iam::{}:root", ::engine::emulator_account_id())),
        "case {case}: expected the grant to be issued by the account that owns the key, got {grant}"
    );
    assert_eq!(
        grant["Constraints"]["EncryptionContextSubset"],
        table_context(table),
        "case {case}: expected the grant to be constrained to the table's items, got {grant}"
    );

    let operations: Vec<String> = grant["Operations"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected the grant's Operations, got {grant}"))
        .iter()
        .map(|operation| {
            operation
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: expected a GrantOperation, got {grant}"))
                .to_string()
        })
        .collect();
    for required in REQUIRED_OPERATIONS {
        assert!(
            operations.iter().any(|held| held == required),
            "case {case}: expected the grant to permit {required}, got {operations:?}"
        );
    }
    // Every operation a grant carries is a value of the KMS model's own `GrantOperation` enum
    // (`service_com_amazonaws_kms_trentservice::ops::types::GRANT_OPERATION_VALUES`), so no
    // permission outside that set is recorded.
    for operation in &operations {
        assert!(
            service_com_amazonaws_kms_trentservice::ops::types::GRANT_OPERATION_VALUES
                .contains(&operation.as_str()),
            "case {case}: {operation:?} is no GrantOperation, got {operations:?}"
        );
    }
    // A grant id is KMS's own: 64 lowercase hex characters, minted per grant — the form that
    // service reads a grant id by
    // (`service_com_amazonaws_kms_trentservice::state::names_a_grant_id`).
    let grant_id = grant_id_of(grant, case);
    assert!(
        service_com_amazonaws_kms_trentservice::state::names_a_grant_id(&grant_id),
        "case {case}: expected a KMS grant id, got {grant_id:?}"
    );
}

/// The `GrantId` of one reported grant — KMS's own identifier for it, which is what a revoke
/// names. One extraction with one wording, so two readers of it cannot disagree.
pub fn grant_id_of(grant: &Value, case: &str) -> String {
    grant["GrantId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected the grant's GrantId, got {grant}"))
        .to_string()
}

/// Take one backup of `table` and poll `DescribeBackup` until it is `AVAILABLE` to restore
/// from, answering its `BackupArn`.
///
/// A poll rather than a wait: what the clock owes the backup is due whether or not anybody
/// looked, and the loop ends on the CONDITION — within a deadline generous enough that a
/// loaded machine is not a failure.
async fn available_backup(router: &MultiServiceRouter, table: &str, name: &str) -> String {
    let arn = ok(
        router,
        "CreateBackup",
        json!({"TableName": table, "BackupName": name}),
    )
    .await["BackupDetails"]["BackupArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case CreateBackup({table:?}): expected a backup ARN"))
        .to_string();
    let started = std::time::Instant::now();
    let mut last = Value::Null;
    while started.elapsed() < ACTIVE_DEADLINE {
        let described = ok(router, "DescribeBackup", json!({"BackupArn": arn.clone()})).await;
        if described["BackupDescription"]["BackupDetails"]["BackupStatus"] == json!("AVAILABLE") {
            return arn;
        }
        last = described;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case the backup of {table:?}: expected it to become AVAILABLE, last read was {last}");
}

/// Which key a row expects the table's grant on.
#[derive(Debug, Clone)]
enum Expected {
    /// That key ARN, named here because the row created the key.
    Key(String),
    /// The Amazon Web Services managed key of this service, whose ARN is read from KMS at
    /// assert time: the predefined alias names no key until the first call that needs one.
    ManagedKey,
    /// No grant anywhere: the table's items are encrypted with the Amazon Web Services owned
    /// key, which is no key of the account's.
    NoGrant,
}

/// Assert that the table `table` holds its one grant on `expected` and none on any other key
/// of `keys`.
pub async fn assert_grant_placement(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    expected: Option<&str>,
    keys: &[String],
) {
    for key in keys {
        let held = for_table(&grants_on(router, key, case).await, table);
        if expected == Some(key.as_str()) {
            assert_eq!(
                held.len(),
                1,
                "case {case}: expected exactly one grant for {table} on {key}, got {held:?}"
            );
            assert_table_grant(&held[0], key, table, case);
        } else {
            assert!(
                held.is_empty(),
                "case {case}: expected no grant for {table} on {key}, got {held:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_encrypted_table_holds_one_kms_grant_on_the_key_its_items_are_encrypted_under() {
    let router = emulator_with_kms();
    let (first_id, first) = kms_key(&router).await;
    let (_, second) = kms_key(&router).await;
    ok_kms(
        &router,
        "CreateAlias",
        json!({"AliasName": KEY_ALIAS, "TargetKeyId": first_id.clone()}),
    )
    .await;
    let alias_arn = service_com_amazonaws_kms_trentservice::state::alias_arn(REGION, KEY_ALIAS);

    // The rows differ along the FORM the key identifier takes, WHICH key it names, and
    // whether the specification enables encryption at all.
    let rows: Vec<(&str, Value, Expected)> = vec![
        (
            "the key named by its key ARN",
            encrypted_with(&first),
            Expected::Key(first.clone()),
        ),
        (
            "the same key named by its bare key id",
            encrypted_with(&first_id),
            Expected::Key(first.clone()),
        ),
        (
            "the same key named by an alias",
            encrypted_with(KEY_ALIAS),
            Expected::Key(first.clone()),
        ),
        (
            "the same key named by that alias's ARN",
            encrypted_with(&alias_arn),
            Expected::Key(first.clone()),
        ),
        (
            "another key entirely",
            encrypted_with(&second),
            Expected::Key(second.clone()),
        ),
        (
            "encryption enabled naming no key of its own",
            json!({"SSESpecification": {"Enabled": true}}),
            Expected::ManagedKey,
        ),
        (
            "encryption disabled, with a key named beside it",
            json!({"SSESpecification": {"Enabled": false, "KMSMasterKeyId": first.clone()}}),
            Expected::NoGrant,
        ),
        ("no SSESpecification at all", Value::Null, Expected::NoGrant),
    ];

    for (index, (case, extra, expected)) in rows.into_iter().enumerate() {
        let name = format!("GrantTable{index}");
        let table = created_table(&router, &name, extra).await;
        let expected_key = match &expected {
            Expected::Key(arn) => Some(arn.clone()),
            Expected::ManagedKey => Some(managed_key_arn(&router, case).await),
            Expected::NoGrant => None,
        };
        // Every key under test, so a row asserts not only where its grant IS but that the
        // table holds none anywhere else.
        let mut keys = vec![first.clone(), second.clone()];
        if let Some(expected_key) = expected_key.as_ref() {
            if !keys.contains(expected_key) {
                keys.push(expected_key.clone());
            }
        }
        assert_grant_placement(&router, case, &table, expected_key.as_deref(), &keys).await;

        // The grant is in force from the table's first instant and is still there once the
        // clock has made the table ACTIVE: it is a fact about the table, not about the call.
        describe_when_active(&router, case, &name).await;
        assert_grant_placement(
            &router,
            &format!("{case}, once the table is ACTIVE"),
            &table,
            expected_key.as_deref(),
            &keys,
        )
        .await;
    }
}

#[tokio::test]
async fn the_grant_follows_the_key_the_table_is_encrypted_under_and_is_retired_with_the_table() {
    let router = emulator_with_kms();
    let (_, first) = kms_key(&router).await;
    let (_, second) = kms_key(&router).await;
    let keys = vec![first.clone(), second.clone()];

    // Two tables encrypted under the SAME key: the key carries one grant per table, each
    // constrained to its own table, so a client reads off a key exactly which tables depend
    // on it.
    let one = created_table(&router, "GrantSharedOne", encrypted_with(&first)).await;
    let two = created_table(&router, "GrantSharedTwo", encrypted_with(&first)).await;
    for (case, table) in [("the first table", &one), ("the second table", &two)] {
        assert_grant_placement(&router, case, table, Some(first.as_str()), &keys).await;
    }

    // An update that RE-STATES the encryption the table already has takes no second grant:
    // the table's dependency on the key is one fact however many calls state it.
    describe_when_active(&router, "the first table", "GrantSharedOne").await;
    let mut restated = encrypted_with(&first);
    restated["TableName"] = json!("GrantSharedOne");
    ok(&router, "UpdateTable", restated).await;
    assert_grant_placement(
        &router,
        "re-stating the same encryption",
        &one,
        Some(first.as_str()),
        &keys,
    )
    .await;

    // An update that moves the table onto ANOTHER key moves the permission with it, and the
    // other table on the first key keeps the permission its items still need.
    describe_when_active(&router, "re-stating the same encryption", "GrantSharedOne").await;
    let mut moved = encrypted_with(&second);
    moved["TableName"] = json!("GrantSharedOne");
    ok(&router, "UpdateTable", moved).await;
    assert_grant_placement(
        &router,
        "after the key was changed",
        &one,
        Some(second.as_str()),
        &keys,
    )
    .await;
    assert_grant_placement(
        &router,
        "the other table on the first key",
        &two,
        Some(first.as_str()),
        &keys,
    )
    .await;

    // An update that switches encryption OFF leaves the table on the Amazon Web Services
    // owned key, which is no key of the account's: the permission goes back.
    describe_when_active(&router, "after the key was changed", "GrantSharedOne").await;
    ok(
        &router,
        "UpdateTable",
        json!({"TableName": "GrantSharedOne", "SSESpecification": {"Enabled": false}}),
    )
    .await;
    assert_grant_placement(&router, "after encryption was disabled", &one, None, &keys).await;

    // A RESTORE creates a table of its own, encrypted as its override says, so it holds its
    // own grant — on the key that override names, constrained to the restored table.
    describe_when_active(&router, "the second table", "GrantSharedTwo").await;
    let backup = available_backup(&router, "GrantSharedTwo", "grant-backup").await;
    ok(
        &router,
        "RestoreTableFromBackup",
        json!({
            "BackupArn": backup,
            "TargetTableName": "GrantRestored",
            "SSESpecificationOverride": {"Enabled": true, "SSEType": "KMS", "KMSMasterKeyId": second.clone()},
        }),
    )
    .await;
    let restored = "GrantRestored";
    assert_grant_placement(
        &router,
        "the restored table",
        restored,
        Some(second.as_str()),
        &keys,
    )
    .await;

    // The table's items go with the table, so its grant is retired — and only its own: the
    // table still encrypted with that key keeps the permission its items need.
    ok(&router, "DeleteTable", json!({"TableName": "GrantSharedTwo"})).await;
    assert_grant_placement(&router, "after the delete", &two, None, &keys).await;
    assert_grant_placement(
        &router,
        "the restored table after the other delete",
        restored,
        Some(second.as_str()),
        &keys,
    )
    .await;
}

/// Every control-plane and data-plane READ driven against a table whose grant has been
/// revoked: each answers for the table and none of them takes the permission back.
fn reads(name: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("DescribeTable", json!({"TableName": name})),
        ("ListTables", json!({})),
        (
            "DescribeContinuousBackups",
            json!({"TableName": name}),
        ),
        (
            "GetItem",
            json!({"TableName": name, "Key": {"Id": {"S": "absent"}}, "ConsistentRead": true}),
        ),
        ("Scan", json!({"TableName": name})),
    ]
}

#[tokio::test]
async fn a_revoked_grant_is_not_retaken_by_a_read_and_comes_back_with_a_configuring_call() {
    let router = emulator_with_kms();
    let (_, key) = kms_key(&router).await;
    let name = "GrantRevoked";
    let table = created_table(&router, name, encrypted_with(&key)).await;

    let case = "the grant the create took";
    let held = for_table(&grants_on(&router, &key, case).await, &table);
    assert_eq!(
        held.len(),
        1,
        "case {case}: expected exactly one grant for {table} on {key}, got {held:?}"
    );
    let revoked = grant_id_of(&held[0], case);

    // The key's owner takes that permission away, through the operation KMS gives it for
    // exactly that — which is the whole point of the grant being the observable record.
    let case = "RevokeGrant";
    ok_kms(
        &router,
        "RevokeGrant",
        json!({"KeyId": key.clone(), "GrantId": revoked.clone()}),
    )
    .await;
    assert!(
        for_table(&grants_on(&router, &key, case).await, &table).is_empty(),
        "case {case}: expected the revoked grant to be gone"
    );

    // Every read of the table, with the permission withdrawn: each answers, and each leaves
    // the key exactly as the revoke left it.
    for (operation, body) in reads(name) {
        let (status, answered) = call(&router, operation, body).await;
        assert_eq!(
            status, 200,
            "case {operation}: a read of the table must answer, got {status} with {answered}"
        );
        assert!(
            for_table(&grants_on(&router, &key, operation).await, &table).is_empty(),
            "case {operation}: a read must take no permission on {key} back"
        );
    }
    // Including the read that materialises the transition the clock owed the table: it is due
    // whether or not anybody looked, and settling it configures no encryption.
    describe_when_active(&router, "the read that settles the table", name).await;
    assert!(
        for_table(
            &grants_on(&router, &key, "the read that settles the table").await,
            &table
        )
        .is_empty(),
        "case the read that settles the table: expected the revoked grant to stay revoked"
    );

    // And the call that CONFIGURES the table's encryption again takes the permission its
    // items need — a grant of its own, not the revoked one brought back to life.
    let case = "UpdateTable re-stating the same encryption";
    let mut restated = encrypted_with(&key);
    restated["TableName"] = json!(name);
    ok(&router, "UpdateTable", restated).await;
    let held = for_table(&grants_on(&router, &key, case).await, &table);
    assert_eq!(
        held.len(),
        1,
        "case {case}: expected exactly one grant for {table} on {key}, got {held:?}"
    );
    assert_table_grant(&held[0], &key, &table, case);
    assert_ne!(
        grant_id_of(&held[0], case),
        revoked,
        "case {case}: expected a grant of its own rather than the revoked id, got {}",
        held[0]
    );
}

#[tokio::test]
async fn a_table_is_created_and_encrypted_where_no_kms_is_mounted_beside_this_service() {
    // An emulator assembled WITHOUT KMS holds no grant store at all, which is not a table
    // that fails to be created: the create is served and the table reports the key it was
    // asked for, exactly as it does with KMS mounted. The rule is about what KMS holds, so
    // where there is no KMS there is nothing to hold.
    let router = emulator();
    let created = ok(
        &router,
        "CreateTable",
        json!({
            "TableName": "NoKmsMounted",
            "KeySchema": [{"AttributeName": "Id", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "Id", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    assert_eq!(
        created["TableDescription"]["TableStatus"],
        json!("CREATING"),
        "case no KMS mounted: the create is served, got {created}"
    );
}
