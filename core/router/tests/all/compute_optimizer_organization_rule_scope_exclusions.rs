// SPDX-License-Identifier: CC0-1.0

//! Compute Optimizer Automation's standing check over an organization rule scope whose
//! EXCLUSIONS reach through the organization hierarchy AWS Organizations owns.
//!
//! RULE: a call that writes an organization rule's `organizationConfiguration` is held to
//! the documented standing of the ids that configuration leaves in effect — the effective
//! organization rule mode of each included OU or organization root — and an exclusion
//! reaches as far as an inclusion does ("The rule doesn't apply to accounts in the
//! specified OUs or their child OUs") while taking precedence over it ("Exclusions take
//! precedence over inclusions"). So an included OU that sits UNDER an excluded node puts
//! the rule into effect nowhere and is judged by nothing, while an included node that only
//! CONTAINS an excluded one is still in effect and still judged.
//!
//! Only a cross-service suite can pin this: the parent edge between two OUs is a record
//! the Organizations control plane owns (`CreateOrganizationalUnit` under a parent), while
//! the standing check and the preview that reports where the scope applies are Compute
//! Optimizer Automation's. Both services are mounted on ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them, and every assertion goes over the wire each
//! service publishes (`awsJson1_1` with an `X-Amz-Target` for Organizations, `awsJson1_0`
//! with one for Compute Optimizer Automation).
//!
//! The rows span what the rule generalises over: an OU one and two levels below the root,
//! an exclusion naming the included node's parent and naming the root above it, an
//! exclusion naming a node BELOW the included one, an included node at the default
//! organization rule mode and one at `AnyAllowed`, and a scope with no exclusion at all.
//! The cases where an exclusion names the id directly need no hierarchy and live in the
//! service suite `organization_rule_scope_exclusions`.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region both control planes are addressed in; the credential scope is what routes a
/// request.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefixes each service routes on, and the signing name Compute
/// Optimizer Automation's credential scope carries (each crate's `OPERATIONS.md`).
const ORGANIZATIONS_TARGET_PREFIX: &str = "AWSOrganizationsV20161128";
const AUTOMATION_TARGET_PREFIX: &str = "ComputeOptimizerAutomationService";
const AUTOMATION_SIGNING_NAME: &str = "aco-automation";

/// The `OrganizationRuleMode` value a configuration must supply for an included node,
/// from `smithy_query(query="shape",shape="OrganizationRuleMode")` — spelled out here so a
/// wrong value in the implementation cannot make this suite pass.
const ANY_ALLOWED: &str = "AnyAllowed";

/// What the emulator answered.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code, taken off `__type`, or the empty string on a success.
    fn error_code(&self) -> &str {
        let code = self.body["__type"].as_str().unwrap_or_default();
        code.rsplit('#').next().unwrap_or_default()
    }
}

/// Compute Optimizer Automation and AWS Organizations on one engine.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    /// Both services mounted on one fresh engine, with the caller opted in to Compute
    /// Optimizer Automation over its own wire.
    async fn mounted() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These callers sign nothing, so they must not be refused for it; the credential
        // scope below is what routes each request.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(
                engine,
            ),
        );
        let emulator = Self { router };
        emulator
            .automation_ok(
                "UpdateEnrollmentConfiguration",
                &json!({"status": "Active"}),
                "opt-in",
            )
            .await;
        emulator
    }

    /// Dispatch `request` and read the answer off it.
    async fn dispatch(&self, called: &str, request: ::http::Request<Bytes>) -> Answer {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "case {called:?}: the answer is not JSON ({error}): {:?}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        Answer { status, body }
    }

    /// One AWS Organizations `awsJson1_1` call, routed by its `X-Amz-Target`.
    async fn organizations(&self, operation: &str, body: &Value) -> Answer {
        let request = ::http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("organizations.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "x-amz-target",
                format!("{ORGANIZATIONS_TARGET_PREFIX}.{operation}"),
            )
            .header("authorization", credential_scope("organizations"))
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.dispatch(operation, request).await
    }

    /// One AWS Organizations call, required to succeed.
    async fn organizations_ok(&self, operation: &str, body: &Value, case: &str) -> Value {
        let answer = self.organizations(operation, body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected {operation} to be served, got {} with {}",
            answer.status, answer.body
        );
        answer.body
    }

    /// One Compute Optimizer Automation `awsJson1_0` call, routed by its `X-Amz-Target`.
    async fn automation(&self, operation: &str, body: &Value) -> Answer {
        let request = ::http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("aco-automation.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.0")
            .header(
                "x-amz-target",
                format!("{AUTOMATION_TARGET_PREFIX}.{operation}"),
            )
            .header("authorization", credential_scope(AUTOMATION_SIGNING_NAME))
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.dispatch(operation, request).await
    }

    /// One Compute Optimizer Automation call, required to succeed.
    async fn automation_ok(&self, operation: &str, body: &Value, case: &str) -> Value {
        let answer = self.automation(operation, body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected {operation} to be served, got {} with {}",
            answer.status, answer.body
        );
        answer.body
    }

    /// The organization root's id, read off Organizations' own `ListRoots`.
    async fn root_id(&self, case: &str) -> String {
        let roots = self.organizations_ok("ListRoots", &json!({}), case).await;
        let id = roots["Roots"][0]["Id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            id.starts_with("r-"),
            "case {case:?}: expected a RootId matching ^r-[0-9a-z]{{4,32}}$, got {roots}"
        );
        id
    }

    /// Create an OU named `name` under `parent_id` and answer its id.
    async fn create_organizational_unit(&self, parent_id: &str, name: &str) -> String {
        let created = self
            .organizations_ok(
                "CreateOrganizationalUnit",
                &json!({"ParentId": parent_id, "Name": name}),
                name,
            )
            .await;
        let id = created["OrganizationalUnit"]["Id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            id.starts_with("ou-"),
            "case {name:?}: expected an OrganizationalUnitId, got {created}"
        );
        id
    }

    /// Store `mode` on the OU or root `target_id`.
    async fn put_on_node(&self, target_id: &str, mode: &str, case: &str) {
        self.automation_ok(
            "PutOrganizationEnrollmentConfiguration",
            &json!({
                "target": {"organizationalUnitId": target_id},
                "organizationRuleMode": mode,
            }),
            case,
        )
        .await;
    }

    /// How many rows a paginated listing reports for `request`, walked to the end so no
    /// case depends on a page size.
    async fn count_rows(&self, operation: &str, member: &str, request: &Value, case: &str) -> usize {
        let mut counted = 0usize;
        let mut token: Option<String> = None;
        loop {
            let mut page_request = request.clone();
            if let Some(token) = &token {
                page_request["nextToken"] = json!(token);
            }
            let page = self.automation_ok(operation, &page_request, case).await;
            counted += page[member].as_array().map(Vec::len).unwrap_or_default();
            token = page["nextToken"].as_str().map(ToString::to_string);
            if token.is_none() {
                return counted;
            }
            assert!(
                counted <= 1_000,
                "case {case:?}: the walk must terminate, counted {counted} rows"
            );
        }
    }
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` in [`REGION`]
/// — the signal the router resolves a request's service from. The signature is never
/// checked: this suite runs with request authentication off.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// A create request for an `OrganizationRule` named `name` carrying `configuration`.
fn create_request(name: &str, configuration: Value) -> Value {
    json!({
        "name": name,
        "ruleType": "OrganizationRule",
        "recommendedActionTypes": ["UpgradeEbsVolumeType"],
        "schedule": {
            "scheduleExpression": "30 12 * * ? *",
            "scheduleExpressionTimezone": "UTC",
            "executionWindowInMinutes": 60
        },
        "status": "Active",
        "organizationConfiguration": configuration,
    })
}

/// A write is held to the standing of the nodes its configuration leaves in effect: an
/// included OU the same configuration excludes through the hierarchy is judged by nothing,
/// while one that is still in effect is judged by its effective organization rule mode.
#[tokio::test]
async fn an_organization_rule_scope_is_judged_only_where_its_exclusions_leave_it_in_effect() {
    let emulator = Emulator::mounted().await;
    emulator
        .organizations_ok("CreateOrganization", &json!({}), "create")
        .await;
    let root = emulator.root_id("create").await;
    let parent = emulator.create_organizational_unit(&root, "Parent").await;
    let child = emulator.create_organizational_unit(&parent, "Child").await;
    let allowed = emulator.create_organizational_unit(&root, "Allowed").await;
    emulator.put_on_node(&allowed, ANY_ALLOWED, "any-allowed").await;

    // (case, the configuration the create writes, whether it is served)
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            // Nothing excludes it, and no configuration gives it `AnyAllowed`.
            "a-child-ou-at-the-default-mode",
            json!({"organizationalUnitIds": [child.clone()]}),
            false,
        ),
        (
            // Excluded through its parent: "The rule doesn't apply to accounts in the
            // specified OUs or their child OUs."
            "a-child-ou-under-an-excluded-parent",
            json!({
                "organizationalUnitIds": [child.clone()],
                "excludedOrganizationalUnitIds": [parent.clone()],
            }),
            true,
        ),
        (
            "a-child-ou-under-an-excluded-root",
            json!({
                "organizationalUnitIds": [child.clone()],
                "excludedOrganizationalUnitIds": [root.clone()],
            }),
            true,
        ),
        (
            "an-ou-one-level-down-that-is-itself-excluded",
            json!({
                "organizationalUnitIds": [parent.clone()],
                "excludedOrganizationalUnitIds": [parent.clone()],
            }),
            true,
        ),
        (
            // An exclusion BELOW the included node leaves the rest of that node in
            // effect, so the node is still judged.
            "an-ou-at-the-default-mode-with-its-child-excluded",
            json!({
                "organizationalUnitIds": [parent.clone()],
                "excludedOrganizationalUnitIds": [child.clone()],
            }),
            false,
        ),
        (
            // Two included nodes, one of them excluded through the hierarchy: the other
            // is still judged.
            "an-excluded-child-ou-beside-an-ou-at-the-default-mode",
            json!({
                "organizationalUnitIds": [child.clone(), parent.clone()],
                "excludedOrganizationalUnitIds": [root.clone()],
            }),
            true,
        ),
        (
            // The node in effect has the mode the model requires, so no exclusion is
            // needed for it.
            "an-any-allowed-ou",
            json!({"organizationalUnitIds": [allowed.clone()]}),
            true,
        ),
        (
            "an-any-allowed-ou-beside-an-excluded-child-ou",
            json!({
                "organizationalUnitIds": [allowed.clone(), child.clone()],
                "excludedOrganizationalUnitIds": [parent.clone()],
            }),
            true,
        ),
    ];

    for (case, configuration, served) in &rows {
        let answer = emulator
            .automation("CreateAutomationRule", &create_request(case, configuration.clone()))
            .await;
        if *served {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: a scope left in effect only where the included nodes carry the \
                 required mode is created, got {} with {}",
                answer.status, answer.body
            );
            let rule_arn = answer.body["ruleArn"].as_str().unwrap_or_default().to_string();
            let fetched = emulator
                .automation_ok("GetAutomationRule", &json!({"ruleArn": rule_arn}), case)
                .await;
            assert_eq!(
                &fetched["organizationConfiguration"], configuration,
                "case {case:?}: the stored scope must read back as it was written, got {fetched}"
            );
        } else {
            assert_eq!(
                (answer.status, answer.error_code()),
                (403, "AccessDeniedException"),
                "case {case:?}: an included node still in effect without the required mode is \
                 refused, got {} with {}",
                answer.status,
                answer.body
            );
        }
    }

    // The preview is the other reader of the same four members, and it reports where the
    // scope is actually in effect: a scope whose only included node is excluded through
    // the hierarchy previews nothing, which is why no standing was demanded for it.
    let previewable = emulator
        .count_rows(
            "ListRecommendedActions",
            "recommendedActions",
            &json!({}),
            "previewable",
        )
        .await;
    assert!(
        previewable > 0,
        "case \"previewable\": the opted-in caller has analysed actions to preview, got \
         {previewable}"
    );
    let previewed = emulator
        .count_rows(
            "ListAutomationRulePreview",
            "previewResults",
            &json!({
                "ruleType": "OrganizationRule",
                "recommendedActionTypes": ["UpgradeEbsVolumeType"],
                "organizationScope": {
                    "organizationalUnitIds": [child],
                    "excludedOrganizationalUnitIds": [root],
                },
            }),
            "an-excluded-child-ou",
        )
        .await;
    assert_eq!(
        previewed, 0,
        "case \"an-excluded-child-ou\": a scope its exclusions take out of effect previews \
         nothing, got {previewed}"
    );
}
