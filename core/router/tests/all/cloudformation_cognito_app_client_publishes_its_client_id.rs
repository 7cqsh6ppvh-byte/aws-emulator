// SPDX-License-Identifier: CC0-1.0

//! The app client an `AWS::Cognito::UserPoolClient` declares publishes the id Amazon Cognito
//! assigned it, under the name its own resource type publishes that id as.
//!
//! RULE under test: **a resource type publishes, among the values an `Fn::GetAtt` reads off
//! it, the read-only identifier its owning service assigns — under the name that type's own
//! schema gives it — and that attribute carries the identifier the create answered with, the
//! same value the resource's `Ref` resolves to.** So a template that reads it deploys: the
//! deployment cannot be carried through when an output or another resource's property names an
//! attribute the type publishes none of, and the read resolves to nothing. For an app client
//! the identifier is `ClientId` (`CreateUserPoolClient` answers `UserPoolClient.ClientId`,
//! `ClientIdType`, `@length 1..128`, `@pattern ^[\w+]+$`,
//! `smithy_query(query="shape",shape="ClientIdType")`), which the uniform `Id`/`<Type>Id`
//! naming does not spell for this type — its last segment is `UserPoolClient` — so the read
//! can only resolve from the type's published set.
//!
//! The rows differ along what the rule generalises over: the FORM the read is written in
//! (`Fn::GetAtt`'s long form, its YAML short form, the `${Resource.Attribute}` of an `Fn::Sub`,
//! and a read inside ANOTHER resource's property rather than in an output), the template
//! language (JSON, YAML short forms), whether the client's declaration names it or leaves
//! CloudFormation to name it, whether it asks for a generated secret, the declared
//! `RefreshTokenValidity` (a day, 45 days, and the ten years its own `@range 0..315360000`
//! admits as a duration), whether the pool declares `DeletionProtection`, and the Region
//! deployed in.
//!
//! Each row then reads the client back through Amazon Cognito's own `DescribeUserPoolClient`
//! with the published id, so what the attribute carries is the handle that service resolves —
//! and tears the stack down again, after which the pool no longer exists there. Two crates
//! have to agree for the rule to hold (CloudFormation makes the create call, Amazon Cognito
//! serves it), so the suite lives here rather than in either of them. Every expected value is
//! computed from what the row declares and from the ids the owning service minted in the same
//! run; nothing is a literal from a recording.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on a sized thread, through the harness the sibling Cognito suite states
//! once.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::json;

// The harness that assembles the router, signs and dispatches one call and waits for a stack
// to settle, stated once by the sibling suite that first needed it.
use super::cloudformation_cognito_federation_estate::{
    is_minted_client_id, Wire, BOOT_STACK_SIZE, COGNITO_IDP,
};
// The predicate for an identifier Amazon Cognito minted for a user pool, and the accessor for
// one output of a stack.
use super::cloudformation_provisions_cognito_user_pools::{is_minted_pool_id, output};
use super::query_wire::{element, opt_element, outputs_of};

/// The terminal `StackStatus` a create every resource of which was created rests in — the one
/// a create CloudFormation cannot carry through never reaches, the default `OnFailure=ROLLBACK`
/// taking it to `ROLLBACK_COMPLETE` instead.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The terminal `StackStatus` a deletion that removed every resource rests in.
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// One row: a template declaring a pool and an app client of it, every output of which reads
/// the client's published id, and what the rule says each read must then carry.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is where both resources live.
    region: &'static str,
    /// The stack name the row deploys under.
    stack: &'static str,
    /// The template body, in the language the row writes it in.
    template: &'static str,
    /// The output keys that read the client's id other than through `Ref`, each of which must
    /// carry exactly what `Ref` does.
    id_reads: &'static [&'static str],
    /// The `ClientName` the declaration states, or `None` for a client CloudFormation names.
    declared_client_name: Option<&'static str>,
    /// Whether the declaration asks Amazon Cognito to generate the client's secret.
    generates_a_secret: bool,
    /// The `ExplicitAuthFlows` the declaration states, which the read-back must report.
    explicit_auth_flows: &'static [&'static str],
    /// The `RefreshTokenValidity` the declaration states, which the read-back must report.
    refresh_token_validity: i64,
    /// The `DeletionProtection` the pool's declaration states, or `None` where it states none.
    deletion_protection: Option<&'static str>,
    /// The user-pool group whose `Description` reads the client's id, as `(group name)`, for a
    /// row that declares one: what another RESOURCE's property resolved the read to has to be
    /// the minted id too, which is only observable in the service that holds the group.
    group_named: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a named client with a generated secret, the id read with Fn::GetAtt's long form",
        region: "us-east-1",
        stack: "cfn-cognito-client-id-json",
        template: r#"{
            "Resources": {
                "Pool": {
                    "Type": "AWS::Cognito::UserPool",
                    "Properties": {
                        "UserPoolName": "client-id-directory",
                        "DeletionProtection": "INACTIVE"
                    }
                },
                "PoolClient": {
                    "Type": "AWS::Cognito::UserPoolClient",
                    "Properties": {
                        "ClientName": "client-id-app",
                        "UserPoolId": { "Ref": "Pool" },
                        "GenerateSecret": true,
                        "ExplicitAuthFlows": [
                            "ALLOW_REFRESH_TOKEN_AUTH",
                            "ALLOW_USER_PASSWORD_AUTH"
                        ],
                        "RefreshTokenValidity": 45
                    }
                }
            },
            "Outputs": {
                "PoolRef": { "Value": { "Ref": "Pool" } },
                "ClientRef": { "Value": { "Ref": "PoolClient" } },
                "ClientGetAttClientId": {
                    "Value": { "Fn::GetAtt": ["PoolClient", "ClientId"] }
                },
                "ClientSecret": { "Value": { "Fn::GetAtt": ["PoolClient", "ClientSecret"] } }
            }
        }"#,
        id_reads: &["ClientGetAttClientId"],
        declared_client_name: Some("client-id-app"),
        generates_a_secret: true,
        explicit_auth_flows: &["ALLOW_REFRESH_TOKEN_AUTH", "ALLOW_USER_PASSWORD_AUTH"],
        refresh_token_validity: 45,
        deletion_protection: Some("INACTIVE"),
        group_named: None,
    },
    Row {
        case: "an unnamed public client in YAML, the id read with !GetAtt and with !Sub",
        region: "ap-southeast-2",
        stack: "cfn-cognito-client-id-yaml",
        template: "Resources:\n  \
                   Pool:\n    \
                   Type: AWS::Cognito::UserPool\n    \
                   Properties:\n      \
                   UserPoolName: yaml-client-id-directory\n  \
                   PoolClient:\n    \
                   Type: AWS::Cognito::UserPoolClient\n    \
                   Properties:\n      \
                   UserPoolId: !Ref Pool\n      \
                   GenerateSecret: false\n      \
                   ExplicitAuthFlows:\n        \
                   - ALLOW_USER_SRP_AUTH\n        \
                   - ALLOW_REFRESH_TOKEN_AUTH\n      \
                   RefreshTokenValidity: 1\n\
                   Outputs:\n  \
                   PoolRef:\n    \
                   Value: !Ref Pool\n  \
                   ClientRef:\n    \
                   Value: !Ref PoolClient\n  \
                   ClientGetAttClientId:\n    \
                   Value: !GetAtt PoolClient.ClientId\n  \
                   ClientSubClientId:\n    \
                   Value: !Sub '${PoolClient.ClientId}'\n",
        id_reads: &["ClientGetAttClientId", "ClientSubClientId"],
        declared_client_name: None,
        generates_a_secret: false,
        explicit_auth_flows: &["ALLOW_USER_SRP_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        refresh_token_validity: 1,
        deletion_protection: None,
        group_named: None,
    },
    Row {
        case: "a client whose id another resource's property reads, at the ten-year validity \
               bound",
        region: "eu-west-1",
        stack: "cfn-cognito-client-id-consumed",
        template: r#"{
            "Resources": {
                "Pool": {
                    "Type": "AWS::Cognito::UserPool",
                    "Properties": {
                        "UserPoolName": "consumed-client-id-directory",
                        "DeletionProtection": "INACTIVE"
                    }
                },
                "PoolClient": {
                    "Type": "AWS::Cognito::UserPoolClient",
                    "Properties": {
                        "ClientName": "consumed-client-app",
                        "UserPoolId": { "Ref": "Pool" },
                        "GenerateSecret": true,
                        "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH"],
                        "RefreshTokenValidity": 3650
                    }
                },
                "Audience": {
                    "Type": "AWS::Cognito::UserPoolGroup",
                    "Properties": {
                        "UserPoolId": { "Ref": "Pool" },
                        "GroupName": "client-id-audience",
                        "Description": { "Fn::GetAtt": ["PoolClient", "ClientId"] }
                    }
                }
            },
            "Outputs": {
                "PoolRef": { "Value": { "Ref": "Pool" } },
                "ClientRef": { "Value": { "Ref": "PoolClient" } },
                "ClientGetAttClientId": {
                    "Value": { "Fn::GetAtt": ["PoolClient", "ClientId"] }
                },
                "ClientSecret": { "Value": { "Fn::GetAtt": ["PoolClient", "ClientSecret"] } }
            }
        }"#,
        id_reads: &["ClientGetAttClientId"],
        declared_client_name: Some("consumed-client-app"),
        generates_a_secret: true,
        explicit_auth_flows: &["ALLOW_ADMIN_USER_PASSWORD_AUTH"],
        refresh_token_validity: 3650,
        deletion_protection: Some("INACTIVE"),
        group_named: Some("client-id-audience"),
    },
];

/// Every row: the stack completes, every read of the app client's `ClientId` carries the
/// identifier Amazon Cognito assigned, that identifier resolves the client there with the
/// configuration the template declared, and the teardown removes the pool again.
#[test]
fn an_app_clients_published_client_id_is_the_one_amazon_cognito_assigned() {
    std::thread::Builder::new()
        .name("cfn-cognito-client-id".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            let wire = Wire {
                router: &router,
                runtime: &runtime,
            };
            for row in ROWS {
                drive(&wire, row);
            }
        })
        .expect("spawn the Cognito app-client id thread")
        .join()
        .expect("an app client's published ClientId must be the one Amazon Cognito assigned");
}

/// One row, from the deploy to the teardown.
fn drive(wire: &Wire<'_>, row: &Row) {
    let case = row.case;
    let region = row.region;

    // The DEPLOY. A template whose output or whose resource property reads an attribute the
    // type publishes none of cannot be carried through, so reaching CREATE_COMPLETE is itself
    // the first half of the rule.
    let created = wire.cloudformation(
        region,
        "CreateStack",
        &[("StackName", row.stack), ("TemplateBody", row.template)],
    );
    assert_eq!(
        created.status,
        200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {} with body {:?}",
        created.status,
        created.text()
    );
    // The stack's own id, which is what a read of the stack takes once it has been deleted.
    let stack_id = element(&created.text(), "StackId");
    let described = wire.settled(region, &stack_id, case);
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE:?}; it recorded {:?}",
        wire.event_reasons(region, &stack_id)
    );
    let outputs = outputs_of(&described);

    let pool = output(&outputs, "PoolRef", case);
    assert!(
        is_minted_pool_id(&pool, region),
        "case {case:?}: expected the published pool handle to be the id Amazon Cognito minted, \
         got {pool:?}"
    );
    let client = output(&outputs, "ClientRef", case);
    assert!(
        is_minted_client_id(&client),
        "case {case:?}: expected Ref of the app client to be an id ClientIdType admits, got \
         {client:?}"
    );

    // Every other form the row reads the id in carries exactly what `Ref` does.
    for key in row.id_reads {
        let read = output(&outputs, key, case);
        assert_eq!(
            read, client,
            "case {case:?}: expected the {key:?} read of the app client's ClientId to be the \
             published id {client:?}, got {read:?}"
        );
    }
    if let Some(declared) = row.declared_client_name {
        assert_ne!(
            client, declared,
            "case {case:?}: expected the published id to be the one Amazon Cognito assigned \
             rather than the declared ClientName"
        );
    }

    // The ROUND TRIP: that id is the handle the owning service resolves, and the client it
    // resolves to carries what the declaration asked for.
    let answered = wire.rpc_ok(
        COGNITO_IDP,
        true,
        region,
        "DescribeUserPoolClient",
        &json!({"UserPoolId": &pool, "ClientId": &client}),
        case,
    );
    let held = &answered["UserPoolClient"];
    assert_eq!(
        held["ClientId"].as_str(),
        Some(client.as_str()),
        "case {case:?}: expected the described client to carry the published id, got {answered}"
    );
    assert_eq!(
        held["UserPoolId"].as_str(),
        Some(pool.as_str()),
        "case {case:?}: expected the client to live in the pool the stack published, got \
         {answered}"
    );
    match row.declared_client_name {
        Some(declared) => assert_eq!(
            held["ClientName"].as_str(),
            Some(declared),
            "case {case:?}: expected the declared ClientName, got {answered}"
        ),
        None => {
            let name = held["ClientName"].as_str().unwrap_or_default();
            assert!(
                name.starts_with(row.stack) && name.contains("Client"),
                "case {case:?}: expected the client to be created under the name CloudFormation \
                 generated, got {name:?}"
            );
        }
    }
    let mut flows: Vec<String> = held["ExplicitAuthFlows"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|flow| flow.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    flows.sort();
    let mut declared_flows: Vec<String> = row
        .explicit_auth_flows
        .iter()
        .map(ToString::to_string)
        .collect();
    declared_flows.sort();
    assert_eq!(
        flows, declared_flows,
        "case {case:?}: expected the declared auth flows {declared_flows:?}, got {flows:?}"
    );
    assert_eq!(
        held["RefreshTokenValidity"].as_i64(),
        Some(row.refresh_token_validity),
        "case {case:?}: expected the declared RefreshTokenValidity {}, got {answered}",
        row.refresh_token_validity
    );
    let secret = held["ClientSecret"].as_str().unwrap_or_default();
    if row.generates_a_secret {
        assert!(
            !secret.is_empty(),
            "case {case:?}: a client that asked for a generated secret holds one, got \
             {answered}"
        );
        assert_eq!(
            output(&outputs, "ClientSecret", case),
            secret,
            "case {case:?}: expected the published ClientSecret to be the one Amazon Cognito \
             generated"
        );
    } else {
        assert!(
            secret.is_empty(),
            "case {case:?}: a client that asked for no secret holds none, got {answered}"
        );
    }

    // The pool's own declared property round-trips too, where the row declares one.
    if let Some(protection) = row.deletion_protection {
        let read = wire.rpc_ok(
            COGNITO_IDP,
            true,
            region,
            "DescribeUserPool",
            &json!({"UserPoolId": &pool}),
            case,
        );
        assert_eq!(
            read["UserPool"]["DeletionProtection"].as_str(),
            Some(protection),
            "case {case:?}: expected the declared DeletionProtection {protection:?}, got {read}"
        );
    }

    // What ANOTHER resource's property resolved the read to is the minted id as well, which is
    // only observable where that resource is held.
    if let Some(group) = row.group_named {
        let read = wire.rpc_ok(
            COGNITO_IDP,
            true,
            region,
            "GetGroup",
            &json!({"UserPoolId": &pool, "GroupName": group}),
            case,
        );
        assert_eq!(
            read["Group"]["Description"].as_str(),
            Some(client.as_str()),
            "case {case:?}: expected the group's description to carry the minted client id \
             {client:?}, got {read}"
        );
    }

    // The TEARDOWN: the stack's delete removes the pool, so the handle stops resolving there
    // with the modelled 404 and the message that operation words for a pool it does not hold.
    let deleted = wire.cloudformation(region, "DeleteStack", &[("StackName", row.stack)]);
    assert_eq!(
        deleted.status,
        200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {} with body {:?}",
        deleted.status,
        deleted.text()
    );
    let torn_down = wire.settled(region, &stack_id, case);
    assert_eq!(
        opt_element(&torn_down, "StackStatus").as_deref(),
        Some(DELETE_COMPLETE),
        "case {case:?}: expected the teardown to reach {DELETE_COMPLETE:?}; it recorded {:?}",
        wire.event_reasons(region, &stack_id)
    );
    let gone = wire.rpc(
        COGNITO_IDP,
        true,
        region,
        "DescribeUserPoolClient",
        &json!({"UserPoolId": &pool, "ClientId": &client}),
    );
    assert_eq!(
        gone.status,
        400,
        "case {case:?}: expected the deleted pool's client to stop resolving, got {} with body \
         {:?}",
        gone.status,
        gone.text()
    );
    let refusal = gone.json();
    assert!(
        refusal["__type"]
            .as_str()
            .is_some_and(|code| code.ends_with("ResourceNotFoundException")),
        "case {case:?}: expected ResourceNotFoundException for the deleted pool, got {refusal}"
    );
    let worded = format!("User pool {pool} does not exist.");
    assert_eq!(
        refusal["message"].as_str().or(refusal["Message"].as_str()),
        Some(worded.as_str()),
        "case {case:?}: expected the refusal to name the pool of the request, got {refusal}"
    );
}
