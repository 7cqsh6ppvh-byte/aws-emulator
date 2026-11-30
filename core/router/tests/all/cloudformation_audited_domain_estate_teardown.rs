// SPDX-License-Identifier: CC0-1.0

//! The TEAR-DOWN half of a CloudFormation-deployed, audited Amazon OpenSearch Service estate:
//! the index a client deletes through the domain's REST data plane, and the stack delete that
//! takes the domain and the log groups it published to away again.
//!
//! RULE: **a stack's DELETE removes every resource that stack created from the service that
//! owns it — so the domain is gone from Amazon OpenSearch Service, its log groups are gone
//! from Amazon CloudWatch Logs, the stack is reported `DELETE_COMPLETE` under its own id, a
//! read of the resources of the gone stack is refused with this service's "does not exist"
//! sentence, and a second delete of it is a no-op that leaves it gone.** Beside it, the
//! data-plane rule the same tear-down exercises: **an index whose DELETE was acknowledged is
//! gone, so a document read addressed to it is refused `index_not_found_exception` with HTTP
//! 404 rather than answered `found: false`.**
//!
//! The deploy-and-audit half of this lifecycle is pinned by
//! [`crate::cloudformation_deployed_audited_domain_lifecycle`]; this suite is the half that
//! runs AFTER the estate has been used, which is where a client finds out whether what the
//! stack reported created was ever really there.
//!
//! The rows differ along what the rule generalises over: how many log types the estate
//! published (all four of `LogType`'s values, each to its own group, and `AUDIT_LOGS` alone),
//! whether the client deleted the index through the data plane before destroying the stack or
//! left it standing, and the index and document ids the work addressed.
//!
//! Three crates have to agree for the rule to hold — CloudFormation plans the tear-down and
//! makes the calls, Amazon CloudWatch Logs holds the groups, and Amazon OpenSearch Service
//! holds the domain and serves its data plane — so the suite lives here rather than in any one
//! service's crate.
//!
//! Every wait is for a CONDITION and never for a span: a stack is looked at again until it
//! rests in a status that is not in progress or a generous deadline passes, so nothing here is
//! decided by how fast or how loaded the host is.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element, outputs_of};

/// The Region every request here is signed for, and so the Region every resource below belongs
/// to.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which the declared grant names its groups under.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The statuses a completed deployment and a completed tear-down report.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// How often and how long the suite looks again for a condition it is waiting on. The deadline
/// only has to make the wait TERMINATE: the spans the services behind a stack choose take the
/// time they take, and a loaded host is slower without the rule being any different.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// The service principal a domain's log delivery is made under, which the declared
/// account-scoped policy grants, and the two actions that delivery needs on the groups.
const DELIVERY_PRINCIPAL: &str = "es.amazonaws.com";
const DELIVERY_ACTIONS: [&str; 2] = ["logs:CreateLogStream", "logs:PutLogEvents"];

/// `LogType`'s whole value set (`smithy_query(query="shape",shape="LogType")`), each paired
/// with the logical id of the log group a template declares for it and with the suffix that
/// group's own name carries.
const LOG_TYPES: [(&str, &str, &str); 4] = [
    ("AUDIT_LOGS", "AuditLogGroup", "audit"),
    ("ES_APPLICATION_LOGS", "AppLogGroup", "app"),
    ("INDEX_SLOW_LOGS", "SlowIndexLogGroup", "slow-index"),
    ("SEARCH_SLOW_LOGS", "SlowSearchLogGroup", "slow-search"),
];

/// The logical ids of the domain and of the account-scoped grant it depends on.
const DOMAIN_ID: &str = "SearchDomain";
const POLICY_ID: &str = "LogDeliveryPolicy";

/// The template parameters a deployment passes the grant's name, the domain's name and the
/// domain's master user in.
const POLICY_NAME_PARAMETER: &str = "PolicyName";
const DOMAIN_NAME_PARAMETER: &str = "DomainName";
const MASTER_USER_PARAMETER: &str = "MasterUserArn";

/// How long the declared groups keep their records, a value `RetentionInDays`' own set admits.
const RETENTION_IN_DAYS: u64 = 3653;

/// The engine release every row deploys, with an instance type and a volume that release
/// takes, so the only thing a row can fail on is the tear-down under test.
const ENGINE_VERSION: &str = "OpenSearch_2.11";
const INSTANCE_TYPE: &str = "t3.small.search";
const VOLUME_TYPE: &str = "gp3";
const VOLUME_SIZE: u64 = 10;

/// The spelling of the security plugin's audit-configuration resource the setup step
/// addresses.
const AUDIT_PATH: &str = "/_opendistro/_security/api/audit";

/// The error type the OpenSearch REST API refuses a request addressed to an index it does not
/// hold with, and the one it refuses a repeat of a create with.
const INDEX_NOT_FOUND: &str = "index_not_found_exception";

/// The emulator as it is ASSEMBLED, on one engine: CloudFormation reaches the owning services
/// through the in-process callback, and the domain this suite deploys is the domain its signed
/// requests then address.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One awsQuery call of `service`, answered with the HTTP status and the XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One CloudFormation call over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "cloudformation", "2010-05-15", action, members).await
}

/// One Amazon CloudWatch Logs call over its awsJson1_1 wire.
async fn logs(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Logs_20140328.{operation}"))
        .header("authorization", authorization("logs"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Amazon OpenSearch Service control-plane call over its `restJson1` wire.
async fn opensearch(router: &MultiServiceRouter, method: &str, path: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("es.{REGION}.amazonaws.com"))
        .header("authorization", authorization("es"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One signed request to the ADDRESS the domain published, dialled the way a client dials it.
async fn at_endpoint(
    router: &MultiServiceRouter,
    endpoint: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |document| Bytes::from(document.to_string()));
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{endpoint}{path}"))
        .header("host", endpoint.to_string())
        .header("authorization", authorization("es"))
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The ARN of the identity this suite signs with, as `sts:GetCallerIdentity` reports it — the
/// principal each row's template names as the domain's master user.
async fn caller_arn(router: &MultiServiceRouter) -> String {
    let (status, body) = query(router, "sts", "2011-06-15", "GetCallerIdentity", &[]).await;
    let arn = opt_element(&body, "Arn").unwrap_or_default();
    assert!(
        status == 200 && arn.starts_with("arn:"),
        "setup: GetCallerIdentity must report the signing identity, got {status} with {body}"
    );
    arn
}

/// The name a deployment of `stack` declares for the group of the log type `suffix` names.
fn group_name(stack: &str, suffix: &str) -> String {
    format!("{stack}-{suffix}")
}

/// The template a deployment of `stack` carries: a log group per published log type, one
/// account-scoped grant over them, and the fine-grained-access-control domain that publishes to
/// them — the estate the audited document-request lifecycle is deployed as.
fn template(published: &[(&str, &str, &str)], stack: &str) -> String {
    let mut resources = Map::new();
    for (_, logical_id, suffix) in published {
        resources.insert(
            (*logical_id).to_string(),
            json!({
                "Type": "AWS::Logs::LogGroup",
                "Properties": {
                    "LogGroupName": group_name(stack, suffix),
                    "RetentionInDays": RETENTION_IN_DAYS,
                },
            }),
        );
    }
    let logical_ids: Vec<String> = published
        .iter()
        .map(|(_, logical_id, _)| (*logical_id).to_string())
        .collect();
    let resource_list = logical_ids
        .iter()
        .map(|logical_id| format!("\\\"${{{logical_id}.Arn}}\\\""))
        .collect::<Vec<String>>()
        .join(",");
    let actions = DELIVERY_ACTIONS
        .iter()
        .map(|action| format!("\\\"{action}\\\""))
        .collect::<Vec<String>>()
        .join(",");
    let document = format!(
        "{{\\\"Version\\\":\\\"2012-10-17\\\",\\\"Statement\\\":[{{\
         \\\"Effect\\\":\\\"Allow\\\",\
         \\\"Principal\\\":{{\\\"Service\\\":\\\"{DELIVERY_PRINCIPAL}\\\"}},\
         \\\"Action\\\":[{actions}],\
         \\\"Resource\\\":[{resource_list}]}}]}}"
    );
    let document: Value = serde_json::from_str(&format!("\"{document}\""))
        .expect("the declared policy document is one JSON string");
    resources.insert(
        POLICY_ID.to_string(),
        json!({
            "Type": "AWS::Logs::ResourcePolicy",
            "DependsOn": logical_ids,
            "Properties": {
                "PolicyName": { "Ref": POLICY_NAME_PARAMETER },
                "PolicyDocument": { "Fn::Sub": document },
            },
        }),
    );

    let mut options = Map::new();
    for (log_type, logical_id, _) in published {
        options.insert(
            (*log_type).to_string(),
            json!({
                "Enabled": true,
                "CloudWatchLogsLogGroupArn": { "Fn::GetAtt": [logical_id, "Arn"] },
            }),
        );
    }
    resources.insert(
        DOMAIN_ID.to_string(),
        json!({
            "Type": "AWS::OpenSearchService::Domain",
            "DependsOn": [POLICY_ID],
            "Properties": {
                "DomainName": { "Ref": DOMAIN_NAME_PARAMETER },
                "EngineVersion": ENGINE_VERSION,
                "ClusterConfig": { "InstanceType": INSTANCE_TYPE, "InstanceCount": 1 },
                "EBSOptions": {
                    "EBSEnabled": true,
                    "VolumeType": VOLUME_TYPE,
                    "VolumeSize": VOLUME_SIZE,
                },
                "EncryptionAtRestOptions": { "Enabled": true },
                "NodeToNodeEncryptionOptions": { "Enabled": true },
                "DomainEndpointOptions": { "EnforceHTTPS": true },
                "AdvancedSecurityOptions": {
                    "Enabled": true,
                    "InternalUserDatabaseEnabled": false,
                    "MasterUserOptions": {
                        "MasterUserARN": { "Ref": MASTER_USER_PARAMETER },
                    },
                },
                "AccessPolicies": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": {
                            "AWS": {
                                "Fn::Sub": "arn:${AWS::Partition}:iam::${AWS::AccountId}:root",
                            },
                        },
                        "Action": "es:*",
                        "Resource": "*",
                    }],
                },
                "LogPublishingOptions": Value::Object(options),
            },
        }),
    );

    let mut outputs = json!({
        "OpenSearchDomainName": { "Value": { "Ref": DOMAIN_ID } },
        "OpenSearchDomainEndpoint": {
            "Value": { "Fn::GetAtt": [DOMAIN_ID, "DomainEndpoint"] },
        },
        "OpenSearchDomainArn": { "Value": { "Fn::GetAtt": [DOMAIN_ID, "Arn"] } },
    });
    for (_, logical_id, _) in published {
        outputs[format!("{logical_id}Name")] = json!({ "Value": { "Ref": logical_id } });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "an audited search domain and the log groups it publishes to",
        "Parameters": {
            POLICY_NAME_PARAMETER: { "Type": "String" },
            DOMAIN_NAME_PARAMETER: { "Type": "String" },
            MASTER_USER_PARAMETER: { "Type": "String" },
        },
        "Resources": Value::Object(resources),
        "Outputs": outputs,
    })
    .to_string()
}

/// The `StackStatus` the stack `stack_id` reports now, with the answer it was read from.
async fn stack_status(router: &MultiServiceRouter, stack_id: &str) -> (String, String) {
    let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack_id)]).await;
    assert_eq!(
        status, 200,
        "DescribeStacks {stack_id:?}: expected HTTP 200, got {status} with {body}"
    );
    (opt_element(&body, "StackStatus").unwrap_or_default(), body)
}

/// Wait until the stack rests in a status that is not an operation in progress, and answer that
/// status with the `DescribeStacks` answer it was read from.
async fn settled_stack(router: &MultiServiceRouter, stack_id: &str) -> (String, String) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    let mut last = stack_status(router, stack_id).await;
    while last.0.ends_with("_IN_PROGRESS") && Instant::now() < giving_up_at {
        tokio::time::sleep(POLL_INTERVAL).await;
        last = stack_status(router, stack_id).await;
    }
    last
}

/// Every resource failure the stack recorded, so a case can say WHY it did not settle.
async fn failure_reasons(router: &MultiServiceRouter, stack_id: &str) -> Vec<String> {
    let (_, body) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack_id)]).await;
    elements(&body, "ResourceStatusReason")
}

/// One row: the estate it deploys, what it publishes, and the work it does on the deployed
/// domain before the estate is destroyed.
struct Row {
    case: &'static str,
    stack: &'static str,
    domain: &'static str,
    /// The log types the deployed domain publishes, each to a group of its own.
    published: &'static [(&'static str, &'static str, &'static str)],
    /// The index the audited work addresses, and the document it seeds.
    index: &'static str,
    document: &'static str,
    /// Whether the client deletes the index through the data plane before destroying the stack.
    deletes_index: bool,
}

/// The table: one row per way a destroyed estate differs from another in what it published, in
/// what the client left behind on the domain, and in what its work addressed.
fn rows() -> Vec<Row> {
    vec![
        // The recorded shape: all four log types, each to the stack's own group, and a client
        // that deletes its index before destroying the estate.
        Row {
            case: "all four log types, the index deleted before the estate is destroyed",
            stack: "osds-teardown-fourlogs",
            domain: "osds-teardown-fourlogs",
            published: &LOG_TYPES,
            index: "changesets",
            document: "seeded",
            deletes_index: true,
        },
        // The audit log ALONE, and an estate destroyed with its index still standing: the
        // tear-down is the stack's, not the client's.
        Row {
            case: "the audit log alone, the index left standing",
            stack: "osds-teardown-auditonly",
            domain: "osds-teardown-auditonly",
            published: &LOG_TYPES[..1],
            index: "a",
            document: "0",
            deletes_index: false,
        },
    ]
}

/// Deploy one row's estate and answer `(the stack id, the outputs the deployment published)`.
async fn deploy(router: &MultiServiceRouter, row: &Row, master_user: &str) -> (String, BTreeMap<String, String>) {
    let case = row.case;
    let policy_name = format!("{}-delivery", row.stack);
    let body = template(row.published, row.stack);
    let (status, answer) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", &body),
            ("Parameters.member.1.ParameterKey", POLICY_NAME_PARAMETER),
            ("Parameters.member.1.ParameterValue", &policy_name),
            ("Parameters.member.2.ParameterKey", DOMAIN_NAME_PARAMETER),
            ("Parameters.member.2.ParameterValue", row.domain),
            ("Parameters.member.3.ParameterKey", MASTER_USER_PARAMETER),
            ("Parameters.member.3.ParameterValue", master_user),
        ],
    )
    .await;
    assert!(
        status == 200 && answer.contains("StackId"),
        "case {case:?}: expected CreateStack to be accepted, got {status} with {answer}"
    );
    let stack_id = element(&answer, "StackId");

    let (reported, settled) = settled_stack(router, &stack_id).await;
    assert_eq!(
        reported, CREATE_COMPLETE,
        "case {case:?}: expected the declared estate to deploy, got {reported} with the \
         resource failures {:?}",
        failure_reasons(router, &stack_id).await
    );
    let outputs = outputs_of(&settled);
    for key in [
        "OpenSearchDomainName",
        "OpenSearchDomainEndpoint",
        "OpenSearchDomainArn",
    ] {
        assert!(
            outputs.get(key).is_some_and(|value| !value.is_empty()),
            "case {case:?}: expected the stack to publish a non-empty {key}, got {outputs:?}"
        );
    }
    assert_eq!(
        outputs.get("OpenSearchDomainName").map(String::as_str),
        Some(row.domain),
        "case {case:?}: expected the stack to publish the domain it was asked to name, got \
         {outputs:?}"
    );
    assert_eq!(
        outputs.get("OpenSearchDomainArn").map(String::as_str),
        Some(format!("arn:aws:es:{REGION}:{ACCOUNT}:domain/{}", row.domain).as_str()),
        "case {case:?}: expected the stack to publish the domain's own ARN, got {outputs:?}"
    );
    for (_, logical_id, suffix) in row.published {
        let key = format!("{logical_id}Name");
        assert_eq!(
            outputs.get(&key).map(String::as_str),
            Some(group_name(row.stack, suffix).as_str()),
            "case {case:?}: expected the stack to publish the {logical_id} group's name, got \
             {outputs:?}"
        );
    }
    (stack_id, outputs)
}

/// The patch a client's setup step writes: auditing on, both layers on, no category excluded.
fn enabling_patch() -> Value {
    json!([
        { "op": "replace", "path": "/config/enabled", "value": true },
        { "op": "replace", "path": "/config/audit/enable_rest", "value": true },
        { "op": "replace", "path": "/config/audit/enable_transport", "value": true },
        { "op": "replace", "path": "/config/audit/disabled_rest_categories", "value": [] },
        { "op": "replace", "path": "/config/audit/disabled_transport_categories", "value": [] },
    ])
}

/// Use the deployed estate the way the audited lifecycle does: enable auditing, create the
/// index, seed one document and read it back.
async fn use_the_estate(router: &MultiServiceRouter, row: &Row, endpoint: &str) {
    let case = row.case;
    let (status, patched) =
        at_endpoint(router, endpoint, "PATCH", AUDIT_PATH, Some(enabling_patch())).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the enabling patch to be taken, got {status} with {patched}"
    );
    let index_path = format!("/{}", row.index);
    let (status, created) = at_endpoint(
        router,
        endpoint,
        "PUT",
        &index_path,
        Some(json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PUT {index_path} to create the index, got {status} with {created}"
    );
    let document_path = format!("/{}/_doc/{}", row.index, row.document);
    let (status, written) = at_endpoint(
        router,
        endpoint,
        "PUT",
        &format!("{document_path}?refresh=true"),
        Some(json!({ "title": "an audited document" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected the seed document to be created, got {status} with {written}"
    );
    let (status, found) = at_endpoint(router, endpoint, "GET", &document_path, None).await;
    assert_eq!(
        (status, found["found"].as_bool()),
        (200, Some(true)),
        "case {case:?}: expected the seeded document to be read back, got {status} with {found}"
    );
}

#[tokio::test]
async fn a_destroyed_estate_takes_its_domain_its_groups_and_its_indexes_with_it() {
    let router = build_router();
    let master_user = caller_arn(&router).await;

    for row in rows() {
        let case = row.case;
        let (stack_id, outputs) = deploy(&router, &row, &master_user).await;
        let endpoint = outputs
            .get("OpenSearchDomainEndpoint")
            .cloned()
            .unwrap_or_default();
        use_the_estate(&router, &row, &endpoint).await;

        let document_path = format!("/{}/_doc/{}", row.index, row.document);
        if row.deletes_index {
            // An index the client deletes is acknowledged gone, and a read addressed to it is
            // then refused as an index the cluster does not hold rather than answered as a
            // document it does not have.
            let index_path = format!("/{}", row.index);
            let (status, deleted) =
                at_endpoint(&router, &endpoint, "DELETE", &index_path, None).await;
            assert_eq!(
                (status, deleted["acknowledged"].as_bool()),
                (200, Some(true)),
                "case {case:?}: expected DELETE {index_path} to be acknowledged, got {status} \
                 with {deleted}"
            );
            let (status, missed) =
                at_endpoint(&router, &endpoint, "GET", &document_path, None).await;
            assert_eq!(
                (status, missed["error"]["type"].as_str()),
                (404, Some(INDEX_NOT_FOUND)),
                "case {case:?}: expected a read of the deleted index to be refused, got \
                 {status} with {missed}"
            );
        }

        // The estate is destroyed: the stack rests DELETE_COMPLETE under its own id.
        let (status, answer) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteStack to be accepted, got {status} with {answer}"
        );
        let (reported, _) = settled_stack(&router, &stack_id).await;
        assert_eq!(
            reported, DELETE_COMPLETE,
            "case {case:?}: expected the estate to be destroyed, got {reported} with the \
             resource failures {:?}",
            failure_reasons(&router, &stack_id).await
        );

        // The domain the stack created is gone from the service that owned it, and so is every
        // group it published to.
        let (status, described) = opensearch(
            &router,
            "GET",
            &format!("/2021-01-01/opensearch/domain/{}", row.domain),
        )
        .await;
        assert!(
            status != 200,
            "case {case:?}: expected the destroyed estate's domain to be gone, got {status} \
             with {described}"
        );
        for (_, logical_id, suffix) in row.published {
            let group = group_name(row.stack, suffix);
            let (status, held) = logs(
                &router,
                "DescribeLogGroups",
                &json!({ "logGroupNamePrefix": group }),
            )
            .await;
            let names: Vec<&str> = held["logGroups"]
                .as_array()
                .map(|groups| {
                    groups
                        .iter()
                        .filter_map(|held| held["logGroupName"].as_str())
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                status == 200 && names.is_empty(),
                "case {case:?}: expected the {logical_id} group {group:?} to be gone, got \
                 {status} with {names:?}"
            );
        }

        // A read of the resources of the stack that is gone is refused with this service's
        // own "does not exist" sentence, naming the stack the request named...
        let (status, refused) =
            cloudformation(&router, "DescribeStackResources", &[("StackName", row.stack)]).await;
        assert_eq!(
            (
                status,
                opt_element(&refused, "Code"),
                opt_element(&refused, "Message"),
            ),
            (
                400,
                Some("ValidationError".to_string()),
                Some(format!("Stack with id {} does not exist", row.stack)),
            ),
            "case {case:?}: expected the gone stack's resources to be refused, got {status} \
             with {refused}"
        );

        // ...and a second delete of it changes nothing: it is taken, and the stack stays gone.
        let (status, again) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a second DeleteStack to be a no-op, got {status} with \
             {again}"
        );
        let (reported, _) = settled_stack(&router, &stack_id).await;
        assert_eq!(
            reported, DELETE_COMPLETE,
            "case {case:?}: expected the destroyed estate to stay destroyed, got {reported}"
        );
    }
}
