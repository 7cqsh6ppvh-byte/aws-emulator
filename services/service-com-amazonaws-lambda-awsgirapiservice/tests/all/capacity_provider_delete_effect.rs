// SPDX-License-Identifier: CC0-1.0

//! WHEN a `DeleteCapacityProvider` takes effect, end to end over the operations that
//! address a capacity provider.
//!
//! RULE: a capacity provider's deletion takes effect as the call that accepts it returns.
//! `DeleteCapacityProvider` answers HTTP 202 with the record it deleted, reporting it in the
//! model's `Deleting` state (`CapacityProviderState` is exactly `Pending | Active | Failed |
//! Deleting`, from
//! `smithy_query(query="shape",shape="CapacityProviderState",model_path="services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json")`),
//! and from that answer on the account holds no such provider: the NEXT call addressing that
//! name is refused `ResourceNotFoundException` (404) exactly as a name that was never
//! created, the provider appears in no listing, and the name is free for a new provider.
//! Nothing a caller does after the delete has to wait for the deletion to settle, and
//! nothing the delete leaves behind outlives the call.
//!
//! That is what lets a client drive the whole lifecycle — create, settle to `Active`,
//! delete, read back the 404 — inside a bounded window: the 404 is the only signal the name
//! is free again, so a delete whose effect arrived later than its own answer left a caller
//! unable to tell whether it had taken.
//!
//! The rows differ along what the rule generalises over: the lifecycle state the provider is
//! in when the delete arrives (`Pending` straight after the create, or `Active` once its
//! activation is due), the configuration it was created with, which documented
//! `CapacityProviderName` form the delete addresses it by, and whether other providers stand
//! beside it — a delete removes exactly the provider it addressed. Each row then asks every
//! operation that addresses a provider, so the deletion is read back through the whole
//! surface and not only through the read.
//!
//! The sentences themselves are pinned by `crate::capacity_provider_refusal_envelope` and
//! `crate::refusal_message_rules`; this suite asserts them again only as the answer the
//! deleted name earns.
//!
//! Nothing here sleeps: the `Pending` -> `Active` transition the clock owes is reached by
//! moving the stored due instant into the past, and the deletion owes the clock nothing.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ComAmazonawsLambdaAwsgirapiserviceState;
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    json_call, make_activation_due, router_on, Answer, ACCOUNT, REGION,
};

/// Where the capacity-provider operations are bound
/// (`smithy_query(query="operation",operation="DeleteCapacityProvider")`:
/// `DELETE /2025-11-30/capacity-providers/{CapacityProviderName}`).
const CAPACITY_PROVIDERS_URI: &str = "/2025-11-30/capacity-providers";

/// The `CapacityProviderState` values this suite names, from the model's
/// `CapacityProviderState` enum (`Pending | Active | Failed | Deleting`).
const STATE_PENDING: &str = "Pending";
/// See [`STATE_PENDING`].
const STATE_ACTIVE: &str = "Active";
/// See [`STATE_PENDING`].
const STATE_DELETING: &str = "Deleting";

/// A well-formed operator role ARN of THIS account, satisfying the modelled pattern of
/// `CapacityProviderPermissionsConfig$CapacityProviderOperatorRoleArn`.
const OPERATOR_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-capacity";

/// The ARN a capacity provider of `name` carries, as the model's `CapacityProviderArn`
/// pattern spells it.
fn provider_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:capacity-provider:{name}")
}

/// The not-found sentence a capacity-provider operation states about `subject`: two fixed
/// clauses around the one value the refusal names.
fn not_found_sentence(subject: &str) -> String {
    format!(
        "Capacity provider not found: {subject}. Check that the ARN is correct and the \
         capacity provider exists in this Region."
    )
}

/// The refusal sentence an answer carries, under either casing this service's error shapes
/// spell the member with.
fn sentence(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_else(|| String::from_utf8_lossy(&answer.body).to_string())
}

/// The body text of an answer, for an assertion message.
fn text(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The `State` the answered `CapacityProvider` reports, or `None` when the answer carries
/// no provider at all.
fn reported_state(answer: &Answer) -> Option<String> {
    answer.json()["CapacityProvider"]["State"]
        .as_str()
        .map(str::to_string)
}

/// `CreateCapacityProvider` of `name` with the configuration `configuration` describes.
async fn create_provider(router: &MultiServiceRouter, name: &str, configuration: &Value) -> Answer {
    let mut body = json!({
        "CapacityProviderName": name,
        "VpcConfig": { "SubnetIds": ["subnet-0123456789abcdef0"], "SecurityGroupIds": [] },
        "PermissionsConfig": { "CapacityProviderOperatorRoleArn": OPERATOR_ROLE },
    });
    for (member, value) in configuration.as_object().expect("an object of members") {
        body[member] = value.clone();
    }
    json_call(router, "POST", CAPACITY_PROVIDERS_URI, &body).await
}

/// `DeleteCapacityProvider` on the provider `reference` names.
async fn delete_provider(router: &MultiServiceRouter, reference: &str) -> Answer {
    json_call(
        router,
        "DELETE",
        &format!("{CAPACITY_PROVIDERS_URI}/{reference}"),
        &Value::Null,
    )
    .await
}

/// `GetCapacityProvider` on the provider `reference` names.
async fn get_provider(router: &MultiServiceRouter, reference: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("{CAPACITY_PROVIDERS_URI}/{reference}"),
        &Value::Null,
    )
    .await
}

/// `UpdateCapacityProvider` on the provider `reference` names.
async fn update_provider(router: &MultiServiceRouter, reference: &str) -> Answer {
    json_call(
        router,
        "PUT",
        &format!("{CAPACITY_PROVIDERS_URI}/{reference}"),
        &json!({ "CapacityProviderScalingConfig": { "MaxVCpuCount": 10 } }),
    )
    .await
}

/// `ListFunctionVersionsByCapacityProvider` on the provider `reference` names.
async fn list_function_versions(router: &MultiServiceRouter, reference: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("{CAPACITY_PROVIDERS_URI}/{reference}/function-versions"),
        &Value::Null,
    )
    .await
}

/// `ListCapacityProviders`, optionally filtered to one `CapacityProviderState`.
async fn list_providers(router: &MultiServiceRouter, state: Option<&str>) -> Answer {
    let uri = match state {
        Some(state) => format!("{CAPACITY_PROVIDERS_URI}?State={state}"),
        None => CAPACITY_PROVIDERS_URI.to_string(),
    };
    json_call(router, "GET", &uri, &Value::Null).await
}

/// The ARNs a listing answer reports, in the order it reported them.
fn listed_arns(answer: &Answer) -> Vec<String> {
    answer.json()["CapacityProviders"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["CapacityProviderArn"].as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The names of every provider the store holds.
fn stored_names(engine: &Arc<engine::InMemoryEngine>) -> Vec<String> {
    engine
        .state::<ComAmazonawsLambdaAwsgirapiserviceState>()
        .lock()
        .capacity_providers
        .keys()
        .cloned()
        .collect()
}

/// One row: a provider created with `configuration`, deleted while in `state_at_delete` and
/// addressed by `by_arn` or by its bare name, with `companions` standing beside it.
struct Row {
    case: &'static str,
    /// The members the create states beyond the required ones.
    configuration: fn() -> Value,
    /// Bring the activation forward before the delete, so the row deletes an `Active`
    /// provider rather than a `Pending` one.
    activate: bool,
    /// Address the provider by its ARN rather than by its bare name.
    by_arn: bool,
    /// Other providers this account holds while the row's provider is deleted.
    companions: &'static [&'static str],
}

/// The rows. Each differs in the state the provider is deleted in, the configuration it
/// carries, the name form the delete addresses it by, or what else the account holds.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a provider still Pending, addressed by its bare name",
            configuration: || json!({}),
            activate: false,
            by_arn: false,
            companions: &[],
        },
        Row {
            case: "a provider that reached Active, addressed by its bare name",
            configuration: || json!({}),
            activate: true,
            by_arn: false,
            companions: &[],
        },
        Row {
            case: "an Active provider addressed by its ARN",
            configuration: || json!({}),
            activate: true,
            by_arn: true,
            companions: &[],
        },
        Row {
            case: "a Pending provider addressed by its ARN",
            configuration: || json!({}),
            activate: false,
            by_arn: true,
            companions: &[],
        },
        Row {
            case: "a fully configured provider, with two others beside it",
            configuration: || {
                json!({
                    "InstanceRequirements": { "Architectures": ["x86_64"] },
                    "CapacityProviderScalingConfig": {
                        "MaxVCpuCount": 16,
                        "ScalingMode": "Auto",
                        "ScalingPolicies": [{
                            "PredefinedMetricType":
                                "LambdaCapacityProviderAverageCPUUtilization",
                            "TargetValue": 60.0,
                        }],
                    },
                    "PropagateTags": { "Mode": "Explicit", "ExplicitTags": { "team": "platform" } },
                    "Tags": { "owner": "platform" },
                })
            },
            activate: true,
            by_arn: false,
            companions: &["kept-one", "kept-two"],
        },
        Row {
            case: "a provider with one other beside it, addressed by its ARN",
            configuration: || json!({ "InstanceRequirements": { "Architectures": ["arm64"] } }),
            activate: false,
            by_arn: true,
            companions: &["kept-only"],
        },
    ]
}

#[tokio::test]
async fn a_delete_takes_effect_as_it_answers_and_frees_the_name() {
    for row in rows() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let name = "lifecycle-provider";
        let case = row.case;

        for companion in row.companions {
            let created = create_provider(&router, companion, &json!({})).await;
            assert_eq!(
                created.status,
                202,
                "case {case:?}: the companion {companion} must be created, got {} {}",
                created.status,
                text(&created)
            );
        }
        let created = create_provider(&router, name, &(row.configuration)()).await;
        assert_eq!(
            (created.status, reported_state(&created)),
            (202, Some(STATE_PENDING.to_string())),
            "case {case:?}: the create must answer 202 {STATE_PENDING}, got {} {}",
            created.status,
            text(&created)
        );

        // The state the provider is IN when the delete arrives is one dimension of the
        // table: a row that activates it reads it back `Active` first, which is the state a
        // client waits for before tearing the provider down.
        if row.activate {
            make_activation_due(&engine);
            let active = get_provider(&router, name).await;
            assert_eq!(
                (active.status, reported_state(&active)),
                (200, Some(STATE_ACTIVE.to_string())),
                "case {case:?}: the provider must settle to {STATE_ACTIVE}, got {} {}",
                active.status,
                text(&active)
            );
        }

        let reference = if row.by_arn {
            provider_arn(name)
        } else {
            name.to_string()
        };

        // The delete is accepted and answers the record it deleted, in the modelled
        // transient state, with the provider's own identity.
        let deleted = delete_provider(&router, &reference).await;
        assert_eq!(
            (deleted.status, reported_state(&deleted)),
            (202, Some(STATE_DELETING.to_string())),
            "case {case:?}: the delete must answer 202 {STATE_DELETING}, got {} {}",
            deleted.status,
            text(&deleted)
        );
        assert_eq!(
            deleted.json()["CapacityProvider"]["CapacityProviderArn"].as_str(),
            Some(provider_arn(name).as_str()),
            "case {case:?}: the delete must answer the provider it deleted, got {}",
            text(&deleted)
        );

        // And from that answer on the account holds no such provider: every operation
        // addressed at the name is refused exactly as a name never created, each stating the
        // value its own sentence names — the ARN for the read and the update, the identifier
        // as supplied for the delete and the version listing.
        for (operation, answer, subject) in [
            (
                "GetCapacityProvider",
                get_provider(&router, &reference).await,
                provider_arn(name),
            ),
            (
                "UpdateCapacityProvider",
                update_provider(&router, &reference).await,
                provider_arn(name),
            ),
            (
                "DeleteCapacityProvider repeated",
                delete_provider(&router, &reference).await,
                reference.clone(),
            ),
            (
                "ListFunctionVersionsByCapacityProvider",
                list_function_versions(&router, &reference).await,
                reference.clone(),
            ),
        ] {
            assert_eq!(
                (answer.status, sentence(&answer)),
                (404, not_found_sentence(&subject)),
                "case {case:?}: {operation} on the deleted provider must be 404 with its \
                 not-found sentence, got {} {}",
                answer.status,
                text(&answer)
            );
            assert!(
                answer.error_code().contains("ResourceNotFoundException"),
                "case {case:?}: {operation} on the deleted provider must be the modelled \
                 ResourceNotFoundException, got {:?}",
                answer.error_code()
            );
        }

        // The listing agrees with the reads: the deleted provider is in none of them, the
        // ones beside it are untouched, and nothing this account holds is `Deleting` — the
        // state belongs to the answer of the delete, not to a record left behind.
        let listed = list_providers(&router, None).await;
        let mut expected: Vec<String> = row.companions.iter().map(|held| provider_arn(held)).collect();
        expected.sort();
        let mut reported = listed_arns(&listed);
        reported.sort();
        assert_eq!(
            (listed.status, reported.clone()),
            (200, expected.clone()),
            "case {case:?}: the listing must report exactly the providers still held, got {} {}",
            listed.status,
            text(&listed)
        );
        let deleting = list_providers(&router, Some(STATE_DELETING)).await;
        assert_eq!(
            (deleting.status, listed_arns(&deleting)),
            (200, Vec::<String>::new()),
            "case {case:?}: no provider this account holds may be {STATE_DELETING}, got {} {}",
            deleting.status,
            text(&deleting)
        );
        assert_eq!(
            stored_names(&engine),
            row.companions
                .iter()
                .map(|held| (*held).to_string())
                .collect::<Vec<_>>(),
            "case {case:?}: the delete must remove exactly the provider it addressed"
        );

        // The name is free again, which is what the 404 told the caller: a new provider
        // takes it, Pending as any create's answer is.
        let recreated = create_provider(&router, name, &json!({})).await;
        assert_eq!(
            (recreated.status, reported_state(&recreated)),
            (202, Some(STATE_PENDING.to_string())),
            "case {case:?}: the deleted provider's name must be free again, got {} {}",
            recreated.status,
            text(&recreated)
        );
    }
}
