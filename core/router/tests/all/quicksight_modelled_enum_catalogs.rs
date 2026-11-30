// SPDX-License-Identifier: CC0-1.0

//! The values a QuickSight request member typed by a modelled enum admits.
//!
//! RULE under test: **where a QuickSight request member is typed by an enum the model
//! declares, EVERY member of that enum names a value the service admits — the write is
//! accepted, the record is stored under that value and the read reports it — and a value
//! the enum has no member for does not satisfy that member's enum value set, so it is
//! refused with a validation error naming the set, storing nothing.**
//!
//! Each case set below is the model's OWN catalog for the enum under test, the generated
//! `ops::types::*_VALUES` slice the handlers validate against
//! (`smithy_query(query="shape",shape="DataSourceType,DataSetImportMode,MemberType")`),
//! so the rows follow the model rather than a frozen copy of it: a member the upstream
//! model adds is driven here as soon as the types are re-rendered, which is what catches
//! the hand-written mapping that only knows the members of an older model — the kind of
//! asset a `MemberType` names, say.
//!
//! The rows vary what the rule generalises over: the enum (three of them, on three
//! operations), every member of each, and — for the refusals — a member's own spelling in
//! the wrong case, a value no member has, and the empty value.
//!
//! It lives beside the router's suites because that is the target this crate adds a suite
//! to without touching a service crate's declaration list, and it drives the emulator as
//! it is ASSEMBLED, which is the wire path a client takes.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_quicksight_quicksight_20180401::ops::types::{
    DATA_SET_IMPORT_MODE_VALUES, DATA_SOURCE_TYPE_VALUES, MEMBER_TYPE_VALUES,
};

/// The account every case uses.
const ACCOUNT: &str = "000000000000";

/// The Region the test client signs for; it is the Region in every ARN below.
const REGION: &str = "us-west-2";

/// The non-terminal `ResourceStatus` a data-source create leaves behind
/// (`smithy_query(query="shape",shape="ResourceStatus")`).
const CREATION_IN_PROGRESS: &str = "CREATION_IN_PROGRESS";

/// The emulator as it is assembled, on one engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // These cases are about the handlers, not about signature verification; the
    // credential scope is still what routes the request.
    router.set_request_authentication(false);
    router
}

/// Dispatch one request signed for `quicksight` in [`REGION`], and answer its status and
/// parsed JSON body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://quicksight.{REGION}.amazonaws.com{path}"))
        .header("host", format!("quicksight.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDQUICKSIGHT/20260101/{REGION}/quicksight/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    let request = builder.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// The error shape a refusal body names.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The resource id a case addresses one member of an enum by: the member's own spelling,
/// lower-cased with its underscores turned into hyphens, so it is a distinct id inside
/// the character class every QuickSight resource id admits (`^[\w\-]+$`).
fn id_for(member: &str) -> String {
    member.to_lowercase().replace('_', "-")
}

/// The ARN of the data source `id` in [`REGION`]: `.../datasource/<DataSourceId>`.
fn data_source_arn(id: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:datasource/{id}")
}

/// `CreateDataSource` of a data source of kind `kind`, carrying no connection parameters:
/// the kind under test is the only input the case varies.
/// Source: smithy_query(query="operation", operation="CreateDataSource").
async fn create_data_source(
    router: &MultiServiceRouter,
    id: &str,
    name: &str,
    kind: &str,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/accounts/{ACCOUNT}/data-sources"),
        Some(&json!({ "DataSourceId": id, "Name": name, "Type": kind })),
    )
    .await
}

/// `DescribeDataSource`: `GET /accounts/{AwsAccountId}/data-sources/{DataSourceId}`.
async fn describe_data_source(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/accounts/{ACCOUNT}/data-sources/{id}"),
        None,
    )
    .await
}

#[tokio::test]
async fn every_data_source_type_the_model_declares_is_stored_and_read_back() {
    let router = emulator();
    assert!(
        !DATA_SOURCE_TYPE_VALUES.is_empty(),
        "the model's DataSourceType catalog is empty, so this table would assert nothing"
    );

    for kind in DATA_SOURCE_TYPE_VALUES {
        let id = id_for(kind);
        let name = format!("{kind} source");
        let arn = data_source_arn(&id);

        let (status, body) = create_data_source(&router, &id, &name, kind).await;
        assert_eq!(
            status, 202,
            "case {kind:?}: the create is accepted, not completed, so it expected 202, got \
             {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(arn),
            "case {kind:?}: the create must report the account+id derived ARN, got {body}"
        );
        assert_eq!(
            body["DataSourceId"],
            json!(id),
            "case {kind:?}: the create echoed the wrong id: {body}"
        );
        assert_eq!(
            body["CreationStatus"],
            json!(CREATION_IN_PROGRESS),
            "case {kind:?}: expected CreationStatus {CREATION_IN_PROGRESS}, got {body}"
        );

        let (status, body) = describe_data_source(&router, &id).await;
        assert_eq!(
            status, 200,
            "case {kind:?}: describe expected 200, got {status} with {body}"
        );
        let reported = &body["DataSource"];
        assert_eq!(
            reported["Type"],
            json!(kind),
            "case {kind:?}: the read must report the kind the create stored, got {body}"
        );
        assert_eq!(
            reported["Arn"],
            json!(arn),
            "case {kind:?}: the read must report the stored ARN, got {body}"
        );
        assert_eq!(
            reported["DataSourceId"],
            json!(id),
            "case {kind:?}: the read must report the stored id, got {body}"
        );
        assert_eq!(
            reported["Name"],
            json!(name),
            "case {kind:?}: the read must report the stored name, got {body}"
        );
    }
}

#[tokio::test]
async fn a_data_source_type_outside_the_models_catalog_is_refused_and_stores_nothing() {
    let router = emulator();
    let a_member = DATA_SOURCE_TYPE_VALUES
        .first()
        .expect("the model declares at least one DataSourceType");

    // The rows: a member's own spelling in the wrong case, a value no member has, and the
    // empty value — none of them a member of the enum, so none of them names a kind.
    let rows: Vec<(&str, String)> = vec![
        ("a member lower-cased", a_member.to_lowercase()),
        ("a kind no member names", "PAPYRUS_SCROLL".to_string()),
        ("the empty value", String::new()),
    ];

    for (index, (case, kind)) in rows.into_iter().enumerate() {
        let id = format!("refused-{index}");
        let (status, body) = create_data_source(&router, &id, "refused", &kind).await;
        assert_eq!(
            status, 400,
            "case {case:?} ({kind:?}): a value outside the model's catalog expected 400, got \
             {status} with {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "ValidationException",
            "case {case:?} ({kind:?}): a value outside the member's enum value set expected \
             ValidationException, got {code:?} in {body}"
        );

        // The refusal stored nothing: the data source the refused create named is not there.
        let (status, body) = describe_data_source(&router, &id).await;
        assert_eq!(
            status, 404,
            "case {case:?} ({kind:?}): the refused data source must not exist, got {status} with \
             {body}"
        );
    }
}

/// A one-entry `PhysicalTableMap` reading `data_source_arn`, so an import-mode case has a
/// data set to create.
fn relational_table_map(data_source_arn: &str) -> Value {
    json!({
        "orders-table": {
            "RelationalTable": {
                "DataSourceArn": data_source_arn,
                "Schema": "public",
                "Name": "orders",
                "InputColumns": [{ "Name": "order_id", "Type": "INTEGER" }],
            }
        }
    })
}

#[tokio::test]
async fn every_data_set_import_mode_the_model_declares_is_stored_and_read_back() {
    let router = emulator();
    assert!(
        !DATA_SET_IMPORT_MODE_VALUES.is_empty(),
        "the model's DataSetImportMode catalog is empty, so this table would assert nothing"
    );

    let source_id = "import-mode-source";
    let (status, body) = create_data_source(&router, source_id, "import modes", "ATHENA").await;
    assert_eq!(
        status, 202,
        "fixture data source: create expected 202, got {status} with {body}"
    );
    let source_arn = data_source_arn(source_id);

    for mode in DATA_SET_IMPORT_MODE_VALUES {
        let id = id_for(mode);
        let (status, body) = call(
            &router,
            "POST",
            &format!("/accounts/{ACCOUNT}/data-sets"),
            Some(&json!({
                "DataSetId": id,
                "Name": format!("{mode} set"),
                "ImportMode": mode,
                "PhysicalTableMap": relational_table_map(&source_arn),
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {mode:?}: create expected 200, got {status} with {body}"
        );

        let (status, body) = call(
            &router,
            "GET",
            &format!("/accounts/{ACCOUNT}/data-sets/{id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {mode:?}: describe expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["DataSet"]["ImportMode"],
            json!(mode),
            "case {mode:?}: the read must report the import mode the create stored, got {body}"
        );
    }

    // And a value the enum has no member for satisfies no import mode, so nothing is
    // stored.
    let (status, body) = call(
        &router,
        "POST",
        &format!("/accounts/{ACCOUNT}/data-sets"),
        Some(&json!({
            "DataSetId": "refused-import-mode",
            "Name": "refused",
            "ImportMode": "CARRIER_PIGEON",
            "PhysicalTableMap": relational_table_map(&source_arn),
        })),
    )
    .await;
    assert_eq!(
        status, 400,
        "case an import mode no member names: expected 400, got {status} with {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, "ValidationException",
        "case an import mode no member names: expected ValidationException, got {code:?} in \
         {body}"
    );
    let (status, body) = call(
        &router,
        "GET",
        &format!("/accounts/{ACCOUNT}/data-sets/refused-import-mode"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "case an import mode no member names: the refused data set must not exist, got {status} \
         with {body}"
    );
}

/// The folder every membership case puts its assets in.
const MEMBER_FOLDER: &str = "members-by-type";

/// The address of one membership, as the model binds the create:
/// `.../folders/{FolderId}/members/{MemberType}/{MemberId}`.
/// Source: smithy_query(query="operation", operation="CreateFolderMembership").
fn membership_path(member_type: &str, member_id: &str) -> String {
    format!("/accounts/{ACCOUNT}/folders/{MEMBER_FOLDER}/members/{member_type}/{member_id}")
}

/// The `(MemberId, MemberArn)` pairs a `FolderMemberList` reports.
fn reported_members(body: &Value) -> Vec<(String, String)> {
    body["FolderMemberList"]
        .as_array()
        .unwrap_or_else(|| panic!("the response must carry a FolderMemberList: {body}"))
        .iter()
        .map(|member| {
            (
                member["MemberId"].as_str().unwrap_or_default().to_string(),
                member["MemberArn"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn every_member_type_the_model_declares_names_an_asset_a_folder_can_hold() {
    let router = emulator();
    assert!(
        !MEMBER_TYPE_VALUES.is_empty(),
        "the model's MemberType catalog is empty, so this table would assert nothing"
    );

    let (status, body) = call(
        &router,
        "POST",
        &format!("/accounts/{ACCOUNT}/folders/{MEMBER_FOLDER}"),
        Some(&json!({ "Name": "Members by type" })),
    )
    .await;
    assert_eq!(
        status, 200,
        "the folder the members go in expected 200, got {status} with {body}"
    );

    // Three of the kinds have a create of their own in this emulator, so for those the ARN
    // the member listing reports can be held against the address the asset itself reports:
    // a folder member IS an asset, so the two are one address. Each asset is created under
    // the id its member type is addressed by, so they line up by construction.
    let mut own_arns: Vec<(&str, String)> = Vec::new();

    let source_id = id_for("DATASOURCE");
    let (status, body) = create_data_source(&router, &source_id, "member source", "ATHENA").await;
    assert_eq!(
        status, 202,
        "fixture data source: create expected 202, got {status} with {body}"
    );
    own_arns.push((
        "DATASOURCE",
        body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("fixture data source: create returned no Arn: {body}"))
            .to_string(),
    ));

    let set_id = id_for("DATASET");
    let (status, body) = call(
        &router,
        "POST",
        &format!("/accounts/{ACCOUNT}/data-sets"),
        Some(&json!({
            "DataSetId": set_id,
            "Name": "member set",
            "ImportMode": "DIRECT_QUERY",
            "PhysicalTableMap": relational_table_map(&data_source_arn(&source_id)),
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture data set: create expected 200, got {status} with {body}"
    );
    own_arns.push((
        "DATASET",
        body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("fixture data set: create returned no Arn: {body}"))
            .to_string(),
    ));

    let topic_id = id_for("TOPIC");
    let (status, body) = call(
        &router,
        "POST",
        &format!("/accounts/{ACCOUNT}/topics"),
        Some(&json!({ "TopicId": topic_id, "Topic": { "Name": "member topic" } })),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture topic: create expected 200, got {status} with {body}"
    );
    own_arns.push((
        "TOPIC",
        body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("fixture topic: create returned no Arn: {body}"))
            .to_string(),
    ));

    let mut expected: Vec<(String, String)> = Vec::new();

    for member_type in MEMBER_TYPE_VALUES {
        let member_id = id_for(member_type);
        let (status, body) =
            call(&router, "PUT", &membership_path(member_type, &member_id), None).await;
        assert_eq!(
            status, 200,
            "case {member_type:?}: adding the member expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["FolderMember"]["MemberId"],
            json!(member_id),
            "case {member_type:?}: the create must report the member it stored, got {body}"
        );
        assert_eq!(
            body["FolderMember"]["MemberType"],
            json!(member_type),
            "case {member_type:?}: the create must report the kind it stored, got {body}"
        );

        let (status, body) = call(
            &router,
            "GET",
            &format!("/accounts/{ACCOUNT}/folders/{MEMBER_FOLDER}/members"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {member_type:?}: listing the members expected 200, got {status} with {body}"
        );
        let listed = reported_members(&body);
        let arn = listed
            .iter()
            .find(|(id, _)| id == &member_id)
            .map(|(_, arn)| arn.clone())
            .unwrap_or_else(|| {
                panic!("case {member_type:?}: the added member is not listed: {body}")
            });

        // The member is addressed by the ARN of the kind of asset its type names: a
        // QuickSight ARN of this account and Region, ending in the id the call added.
        let prefix = format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:");
        assert!(
            arn.starts_with(&prefix) && arn.ends_with(&format!("/{member_id}")),
            "case {member_type:?}: expected an ARN under {prefix} ending in /{member_id}, got \
             {arn:?}"
        );
        if let Some((_, own)) = own_arns.iter().find(|(kind, _)| kind == member_type) {
            assert_eq!(
                &arn, own,
                "case {member_type:?}: the listing must report the asset's own ARN {own:?}, got \
                 {arn:?}"
            );
        }
        expected.push((member_id, arn));
    }

    // Every kind of asset is addressed distinctly, so the folder holds one member per
    // member of the enum rather than several readings of one address.
    let mut distinct: Vec<String> = expected.iter().map(|(_, arn)| arn.clone()).collect();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        MEMBER_TYPE_VALUES.len(),
        "each member type must address its own asset, got {expected:?}"
    );

    // A type the enum has no member for names no kind of asset, so it names no member
    // either: the call is refused and the folder holds exactly what it held before.
    for (case, member_type) in [
        ("a member lower-cased", MEMBER_TYPE_VALUES[0].to_lowercase()),
        ("a kind no member names", "PAPYRUS_SCROLL".to_string()),
    ] {
        let (status, body) =
            call(&router, "PUT", &membership_path(&member_type, "an-asset"), None).await;
        assert_eq!(
            status, 400,
            "case {case:?} ({member_type:?}): expected 400, got {status} with {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "ValidationException",
            "case {case:?} ({member_type:?}): expected ValidationException, got {code:?} in \
             {body}"
        );
    }

    let (status, body) = call(
        &router,
        "GET",
        &format!("/accounts/{ACCOUNT}/folders/{MEMBER_FOLDER}/members"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "listing the members after the refusals expected 200, got {status} with {body}"
    );
    let mut listed = reported_members(&body);
    listed.sort();
    expected.sort();
    assert_eq!(
        listed, expected,
        "the refused calls must store nothing, so the folder holds exactly the members every \
         member of the enum added: {body}"
    );
}
