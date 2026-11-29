// SPDX-License-Identifier: CC0-1.0

//! The AUTHORIZATION GATE every control-plane call of this service is served behind: IAM
//! decides the call, and only a call it permits reaches the operation.
//!
//! AWS decides a request at the IAM layer, ahead of the service looking at what the request
//! asks for: a principal whose identity-based policies do not allow the action — or that an
//! explicit `Deny` covers — is refused rather than served, and the call performs nothing.
//! Nothing is minted, no configuration is replaced, no status moves, and a READ reports
//! nothing, so an unauthorized caller does not learn from the refusal what the account holds.
//! That is a property of the SERVICE's front door and not of one handler, which is why it is
//! taken here once rather than operation by operation: every modelled control-plane operation
//! is served through this wrapper ([`Authorized`]), so an operation added later is decided
//! too.
//!
//! Ahead of the HANDLER, that is: the gate sits inside the wrapper this service states a
//! broken constraint with (`StatedPerOperation`, in [`crate::service`]), because the decision is taken on the BUILT input
//! and a request that never became an input has no resource to be judged about. So a request
//! whose own shape the model refuses is answered as the request violation it is, whoever sent
//! it, and every request that became an input is decided here before the operation sees it.
//!
//! The decision itself is not here. It is [`crate::state::caller_authorization`], the ONE
//! reading of a request's principal, of the documents in force on it and of what they say
//! about `(action, resource)`, whose refusal travels through
//! [`crate::scaffolded::Scaffolded::AccessDenied`] — HTTP 403 with the error code
//! `AccessDeniedException`, the AWS COMMON refusal this model declares no shape for (no
//! operation of this service lists an access error, `smithy_query(query="digest")`). What this
//! module adds is only WHICH action and WHICH resource each request is judged against, and the
//! condition keys it publishes about itself.
//!
//! ## The action
//!
//! The action is the one the IAM Service Authorization Reference publishes for the operation
//! ("Actions defined by AWS Lambda"), read through this service's one reading of that mapping
//! ([`crate::state::published_action`]): `lambda:<ApiName>` for every operation, and the plain
//! read action for the by-ARN layer read, which that reference publishes no action of its own
//! for.
//!
//! ## The resource
//!
//! The resource is what the request's OWN input addresses, built from
//! the identifiers the request carried and the Region it was signed for rather than resolved
//! out of this store — so the decision is the same whether or not that resource exists here.
//! It is read SCHEMA-DRIVEN off the built input, through the tree's one rendering of a shape
//! as a document ([`recorded_shape`]), so the members are this model's own
//! (`smithy_query(query="operation")`) and no second per-operation table is kept: an operation
//! whose input binds one of those members is decided against the resource that member names.
//!
//! A request that addresses no resource of its own — an account-level read, a listing of
//! everything the account holds, a durable-execution callback, which names a callback id and no
//! ARN — is judged against [`crate::state::invoke_authorization::ANY_RESOURCE`], as IAM writes
//! the resource of such a request. A request that names a FUNCTION is judged against that
//! function even where it names it as a FILTER rather than as the thing it acts on (the
//! mapping listing's optional `FunctionName`), which is the one place this reading is narrower
//! than the resource the reference publishes; a grant written at the wildcard covers both
//! readings, so nothing a statement about the operation itself allows is withheld.
//!
//! A document the shared rendering did not finish — it is bounded, since it is the renderer an
//! audit record is built with — carries no identifier, so such a request falls to that same
//! wildcard: the gate asks for a grant at the widest resource rather than at a narrower one it
//! could not read, which is the fail-closed reading [`crate::state::caller_authorization`]
//! takes of everything it cannot establish.
//!
//! ## What this gate does NOT decide
//!
//! * **The INVOCATIONS.** A call that runs a function is decided on the union of the caller's
//!   identity-based policies and the FUNCTION's own resource-based policy, under the action
//!   that entry point is performed under ([`crate::state::invoke_authorization`]), which each
//!   invoking operation takes for itself. Those operations are not served through this
//!   wrapper.
//! * **Whether a layer of ANOTHER account may be addressed at all**, which is that layer
//!   owner's grant to give ([`crate::state::layer_authorization`]) and stays with the
//!   operations that address one.
//! * **Who the caller is and what it holds**, which is the shared reading above.

use ::std::sync::Arc;

use ::serde_json::Value;
use ::service_common::management_events::{recorded_member_name, recorded_shape, WithheldFromRecord};
use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{BoxFuture, ErasedOperation, Operation, OperationContext, Service};

use crate::ops::types::VpcConfig;

/// The members the resource is never read out of, and which are left out of the document the
/// resource is read from: the deployment package, the layer archive, a policy document, the
/// environment and the payloads an execution call carries. Nothing in them addresses a
/// resource, and a caller controls their size.
const PAYLOAD_MEMBERS: &[&str] = &[
    "Content",
    "Environment",
    "InputPayload",
    "Policy",
    "Result",
    "Variables",
    "ZipFile",
];

/// What every ARN this service mints opens with, which is how a member that admits a bare name
/// OR an ARN ([`crate::state::layer_arn`]'s `LayerNameOrArn`) is told apart.
const ARN_PREFIX: &str = "arn:";

/// The operations whose input binds a CODE-SIGNING CONFIGURATION as a value ABOUT the request
/// rather than as the resource it addresses
/// (`smithy_query(query="operation", operation="CreateFunction,PutFunctionCodeSigningConfig")`),
/// so each of them publishes the condition key that configuration carries (see
/// [`crate::state::code_signing_conditions`]).
///
/// An operation that takes a configuration as its own resource publishes nothing: there the ARN
/// is what a statement's `Resource` element is matched against.
const CODE_SIGNING_CONFIG_OPERATIONS: &[&str] = &["CreateFunction", "PutFunctionCodeSigningConfig"];

/// The operations whose input binds a VPC CONFIGURATION
/// (`smithy_query(query="operation", operation="CreateFunction,UpdateFunctionConfiguration")`),
/// so each of them publishes the condition keys that placement carries (see
/// [`crate::state::vpc_conditions`]).
const VPC_CONFIG_OPERATIONS: &[&str] = &["CreateFunction", "UpdateFunctionConfiguration"];

/// The built input as the document the reading below takes: the members named as the tree's
/// one rendering of a shape names them, with the payload members left out.
fn input_document(
    input: &dyn ::aws_smithy_schema::serde::SerializableStruct,
    schema: &::aws_smithy_schema::Schema,
) -> Value {
    recorded_shape(
        input,
        schema,
        WithheldFromRecord {
            omitted: PAYLOAD_MEMBERS,
            ..WithheldFromRecord::default()
        },
    )
}

/// The text member `member` of `document`, or `None` when the request carried no value for it.
fn text_member(document: &Value, member: &str) -> Option<String> {
    document
        .get(recorded_member_name(member))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// The ARN the request `document` ADDRESSES, and
/// [`crate::state::invoke_authorization::ANY_RESOURCE`] for a request that addresses no single
/// resource.
///
/// The members are read off the built input in the order a request narrows what it addresses,
/// each of them this model's own:
///
/// * `UUID` — an EVENT-SOURCE MAPPING, which is its own resource type and which the mapping's
///   own operations address by the id the create minted
///   (`smithy_query(query="operation", operation="GetEventSourceMapping")`);
/// * `FunctionName` — the FUNCTION, in any of the documented reference forms, AT the qualifier
///   the request names: the `Name` of an alias operation, which this model binds as the alias
///   alone (`resourceIdentifier: "Alias"`, `smithy_query(query="operation", operation="GetAlias")`),
///   else the `Qualifier` member. Spelled by the one reading of that pair this crate has
///   ([`crate::state::invoke_authorization::addressed_resource`]), so a grant naming a
///   function, a version or an alias is matched the way the ARN of that qualifier is spelled;
/// * `Resource`, `ResourceArn`, `CodeSigningConfigArn`, `Arn`, `DurableExecutionArn` — the ARN
///   the request carries as the resource it is about: the `TaggableResource` of the tagging
///   trio, the `PolicyResourceArn` of the resource-policy trio, a code-signing configuration, a
///   layer version read by ARN, and one durable execution;
/// * `LayerName` (with `VersionNumber`) — a LAYER, at the version the request addresses, named
///   by a bare name of this account or by an ARN that carries the owning account itself;
/// * `CapacityProviderName` — a capacity provider, by the one spelling its own operations
///   judge ([`crate::state::capacity_provider::judged_resource`]).
///
/// Nothing is read out of the store, so this answers the same ARN whether or not the resource
/// exists, and it is a pure function of what the request named.
fn addressed_in(document: &Value, region: &str) -> String {
    let text = |member: &str| text_member(document, member);
    if let Some(uuid) = text("UUID") {
        return crate::state::event_source_mapping_arn(region, &uuid);
    }
    if let Some(function) = text("FunctionName") {
        let at = text("Name").or_else(|| text("Qualifier"));
        return crate::state::invoke_authorization::addressed_resource(
            region,
            &function,
            at.as_deref(),
        );
    }
    if let Some(arn) = text("Resource")
        .or_else(|| text("ResourceArn"))
        .or_else(|| text("CodeSigningConfigArn"))
        .or_else(|| text("Arn"))
        .or_else(|| text("DurableExecutionArn"))
    {
        return arn;
    }
    if let Some(layer) = text("LayerName") {
        // A `LayerNameOrArn` carries the owning account when it is an ARN, and names a layer of
        // THIS account when it is a bare name; the version follows it the way a
        // `LayerVersionArn` is spelled.
        let addressed = if layer.starts_with(ARN_PREFIX) {
            layer
        } else {
            crate::state::layer_arn(region, &layer)
        };
        return match document
            .get(recorded_member_name("VersionNumber"))
            .and_then(Value::as_i64)
        {
            Some(version) => format!("{addressed}:{version}"),
            None => addressed,
        };
    }
    if let Some(provider) = text("CapacityProviderName") {
        return crate::state::capacity_provider::judged_resource(region, &provider);
    }
    crate::state::invoke_authorization::ANY_RESOURCE.to_string()
}

/// The condition context the request `document` of `operation` publishes, and the keys that
/// operation MODELS — every key it would carry a value for, named whether or not this request
/// supplied one, which is what lets a statement conditioned on a key the request omitted be
/// decided on that absence instead of staying undecidable.
///
/// Both are empty for an operation that publishes none, which is every operation whose input
/// binds neither of the two values a policy writer binds at the IAM layer (see
/// [`CODE_SIGNING_CONFIG_OPERATIONS`] and [`VPC_CONFIG_OPERATIONS`]).
fn published_conditions<Eng: Send + Sync + 'static>(
    engine: &Eng,
    operation: &str,
    document: &Value,
) -> (Vec<(String, String)>, Vec<&'static str>) {
    let mut context: Vec<(String, String)> = Vec::new();
    let mut published: Vec<&'static str> = Vec::new();
    if CODE_SIGNING_CONFIG_OPERATIONS.contains(&operation) {
        context.extend(crate::state::code_signing_config_conditions(
            text_member(document, "CodeSigningConfigArn").as_deref(),
        ));
        published.extend(crate::state::CODE_SIGNING_CONFIG_CONDITION_KEYS);
    }
    if VPC_CONFIG_OPERATIONS.contains(&operation) {
        context.extend(crate::state::vpc_config_conditions(
            engine,
            requested_vpc_config(document).as_ref(),
        ));
        published.extend(crate::state::VPC_CONFIG_CONDITION_KEYS);
    }
    (context, published)
}

/// The VPC configuration the request `document` asks for, or `None` for a request that asks
/// for no attachment.
///
/// Only the two id lists are read, because they are what the condition keys carry; the VPC
/// itself is not a member of the request and is resolved against the account's inventory by
/// the reading that publishes it ([`crate::state::vpc_conditions`]).
fn requested_vpc_config(document: &Value) -> Option<VpcConfig> {
    let config = document.get(recorded_member_name("VpcConfig"))?;
    let ids = |member: &str| {
        config
            .get(recorded_member_name(member))
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
    };
    Some(VpcConfig {
        subnet_ids: ids("SubnetIds"),
        security_group_ids: ids("SecurityGroupIds"),
        ipv6_allowed_for_dual_stack: None,
    })
}

/// One modelled control-plane operation served behind this service's authorization gate.
///
/// It wraps the operation at the TYPED seam ([`Operation`]), so the gate is handed the
/// deserialized input and reads the resource the request addresses off the built shape rather
/// than parsing a body a second time; and the refusal travels through the operation's own error
/// channel, so it is rendered in this service's envelope like every other failure of it.
pub struct Authorized<O, Eng> {
    /// The operation that serves a call IAM permits.
    operation: O,
    /// The shared engine: the STS and IAM stores the decision is read from live there.
    engine: Arc<Eng>,
}

impl<O, Eng> Authorized<O, Eng> {
    /// Wrap one operation, already constructed from the shared engine.
    pub fn new(operation: O, engine: Arc<Eng>) -> Self {
        Self { operation, engine }
    }
}

impl<O, E, Eng> Operation for Authorized<O, Eng>
where
    O: Operation<Error = crate::scaffolded::Scaffolded<E>>,
    E: smithy_server_runtime::OperationError + Send + 'static,
    Eng: Send + Sync + 'static,
{
    type Input = O::Input;
    type Output = O::Output;
    type Error = O::Error;

    const NAME: &'static str = O::NAME;
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = O::INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = O::OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = O::SUCCESS_STATUS;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let region = crate::state::request_region(ctx);
        let document = input_document(&input, O::INPUT_SCHEMA);
        let resource = addressed_in(&document, &region);
        let (context, published) = published_conditions(&*self.engine, O::NAME, &document);
        // Taken BEFORE the operation runs and before this service's store is locked, which is
        // the lock order the gate documents: a refused call changes nothing and reads nothing
        // back.
        crate::state::caller_authorization::authorize_caller(
            &*self.engine,
            ctx,
            &crate::state::published_action(O::NAME),
            &resource,
            &context,
            &published,
        )?;
        self.operation.handle(input, ctx).await
    }
}

impl<O, E, Eng> ErasedOperation for Authorized<O, Eng>
where
    O: Operation<Error = crate::scaffolded::Scaffolded<E>> + ErasedOperation,
    E: smithy_server_runtime::OperationError + Send + 'static,
    Eng: Send + Sync + 'static,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The framework's own per-request sequence, driven with THIS wrapper as the
            // operation, so the handler it calls is the gated one.
            smithy_server_runtime::run_operation_http(
                self,
                svc,
                req,
                ctx,
                super::data_events::JSON_ENVELOPE,
            )
            .await
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // The wrapped operation's modelled schemes: gating a call must not change which
        // credentials sign it.
        self.operation.auth_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Region every row below is decided in.
    const REGION: &str = "us-west-2";

    /// The account this emulator serves, which every ARN it mints carries.
    fn account() -> String {
        ::engine::emulator_account_id().to_string()
    }

    /// One row: what the request carried, and the ARN it addresses.
    struct Row {
        /// What makes this request different from the others.
        case: &'static str,
        /// The request's own members, as the document the gate reads them from.
        document: Value,
        /// The ARN the decision is made about.
        resource: String,
    }

    /// RULE: the resource a call is judged against is the ARN its OWN input addresses, spelled
    /// as the ARN of that resource is spelled — and the any-resource wildcard for a request
    /// that addresses none.
    ///
    /// The rows differ along what the rule generalises over: which kind of resource the request
    /// names, which member names it, whether it names a qualifier, and whether it names one at
    /// all.
    #[test]
    fn a_request_is_judged_against_the_arn_its_own_input_addresses() {
        let account = account();
        let rows = vec![
            Row {
                case: "a function by name",
                document: ::serde_json::json!({ "functionName": "ledger" }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:function:ledger"),
            },
            Row {
                case: "a function at a published version",
                document: ::serde_json::json!({ "functionName": "ledger", "qualifier": "3" }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:function:ledger:3"),
            },
            Row {
                case: "a function at the unpublished version, which carries no qualifier",
                document: ::serde_json::json!({
                    "functionName": "ledger",
                    "qualifier": crate::state::VERSION_LATEST,
                }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:function:ledger"),
            },
            Row {
                case: "an alias of a function, whose name is the alias alone",
                document: ::serde_json::json!({ "functionName": "ledger", "name": "live" }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:function:ledger:live"),
            },
            Row {
                case: "a function by full ARN",
                document: ::serde_json::json!({
                    "functionName":
                        format!("arn:aws:lambda:{REGION}:{account}:function:ledger"),
                }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:function:ledger"),
            },
            Row {
                case: "a function of ANOTHER Region, which addresses none of this endpoint's",
                document: ::serde_json::json!({
                    "functionName": format!("arn:aws:lambda:eu-west-1:{account}:function:ledger"),
                }),
                resource: crate::state::invoke_authorization::ANY_RESOURCE.to_string(),
            },
            Row {
                case: "an event-source mapping by its own id",
                // `UUID` is the member's modelled name, which a document names with its first
                // letter lowered and the rest of the name as the model spells it
                // ([`recorded_member_name`]).
                document: {
                    let mut members = ::serde_json::Map::new();
                    members.insert(
                        recorded_member_name("UUID"),
                        Value::from("11111111-2222-3333-4444-555555555555"),
                    );
                    members.insert("functionName".to_string(), Value::from("ledger"));
                    Value::Object(members)
                },
                resource: format!(
                    "arn:aws:lambda:{REGION}:{account}:event-source-mapping:\
                     11111111-2222-3333-4444-555555555555"
                ),
            },
            Row {
                case: "a tagged resource, by the ARN the request carries",
                document: ::serde_json::json!({
                    "resource": format!("arn:aws:lambda:{REGION}:{account}:function:ledger"),
                }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:function:ledger"),
            },
            Row {
                case: "a resource-policy read, by the ARN the request carries",
                document: ::serde_json::json!({
                    "resourceArn": format!("arn:aws:lambda:{REGION}:{account}:function:ledger:2"),
                }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:function:ledger:2"),
            },
            Row {
                case: "a code-signing configuration, which is its own resource",
                document: ::serde_json::json!({
                    "codeSigningConfigArn":
                        format!("arn:aws:lambda:{REGION}:{account}:code-signing-config:\
                                 csc-0123456789abcdef0"),
                }),
                resource: format!(
                    "arn:aws:lambda:{REGION}:{account}:code-signing-config:csc-0123456789abcdef0"
                ),
            },
            Row {
                case: "a layer version by name and version",
                document: ::serde_json::json!({ "layerName": "shared", "versionNumber": 7 }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:layer:shared:7"),
            },
            Row {
                case: "a layer itself, which a listing addresses",
                document: ::serde_json::json!({ "layerName": "shared" }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:layer:shared"),
            },
            Row {
                case: "a layer version of ANOTHER account, by the ARN the request carries",
                document: ::serde_json::json!({
                    "layerName": "arn:aws:lambda:us-west-2:111122223333:layer:shared",
                    "versionNumber": 2,
                }),
                resource: "arn:aws:lambda:us-west-2:111122223333:layer:shared:2".to_string(),
            },
            Row {
                case: "a layer version read by its own ARN",
                document: ::serde_json::json!({
                    "arn": format!("arn:aws:lambda:{REGION}:{account}:layer:shared:7"),
                }),
                resource: format!("arn:aws:lambda:{REGION}:{account}:layer:shared:7"),
            },
            Row {
                case: "a capacity provider by name",
                document: ::serde_json::json!({ "capacityProviderName": "scale" }),
                resource: crate::state::capacity_provider::judged_resource(REGION, "scale"),
            },
            Row {
                case: "a durable execution, by the ARN the request carries",
                document: ::serde_json::json!({
                    "durableExecutionArn": format!(
                        "arn:aws:lambda:{REGION}:{account}:function:ledger:1/durable-execution/\
                         nightly/01"
                    ),
                }),
                resource: format!(
                    "arn:aws:lambda:{REGION}:{account}:function:ledger:1/durable-execution/\
                     nightly/01"
                ),
            },
            Row {
                case: "a callback, which names no resource ARN",
                document: ::serde_json::json!({ "callbackId": "Y2FsbGJhY2s=" }),
                resource: crate::state::invoke_authorization::ANY_RESOURCE.to_string(),
            },
            Row {
                case: "an account-level read, which addresses no resource of its own",
                document: ::serde_json::json!({}),
                resource: crate::state::invoke_authorization::ANY_RESOURCE.to_string(),
            },
        ];

        for Row {
            case,
            document,
            resource,
        } in rows
        {
            let addressed = addressed_in(&document, REGION);
            assert_eq!(
                addressed, resource,
                "case {case:?}: expected the resource {resource:?}, got {addressed:?}"
            );
        }
    }

    /// RULE: the action a call is judged under is the one IAM publishes for the operation, in
    /// this service's own namespace.
    #[test]
    fn every_operation_is_judged_under_its_published_action() {
        for operation in ["GetFunction", "TagResource", "PublishLayerVersion"] {
            let action = crate::state::published_action(operation);
            assert_eq!(
                action,
                format!("lambda:{operation}"),
                "case {operation:?}: expected this service's own namespace, got {action:?}"
            );
        }
        // The by-ARN layer read performs the read action, which is what the reference
        // publishes for it.
        let by_arn = crate::state::published_action("GetLayerVersionByArn");
        assert_eq!(
            by_arn,
            crate::state::GET_LAYER_VERSION_ACTION,
            "case \"GetLayerVersionByArn\": expected the read action, got {by_arn:?}"
        );
    }

    /// RULE: a request publishes a condition key only where its own input binds that value
    /// ABOUT the request, and the key is modelled whether or not this request carried a value
    /// for it.
    #[test]
    fn the_keys_published_are_the_ones_the_operations_own_input_binds() {
        let configuration = "arn:aws:lambda:us-west-2:000000000000:code-signing-config:\
                             csc-0123456789abcdef0";
        let engine = ::engine::InMemoryEngine::new();
        // (case, the operation, the request's members, the keys it models)
        let rows: Vec<(&str, &str, Value, Vec<&str>)> = vec![
            (
                "a create, which binds both",
                "CreateFunction",
                ::serde_json::json!({
                    "functionName": "ledger",
                    "codeSigningConfigArn": configuration,
                }),
                crate::state::CODE_SIGNING_CONFIG_CONDITION_KEYS
                    .iter()
                    .chain(crate::state::VPC_CONFIG_CONDITION_KEYS)
                    .copied()
                    .collect(),
            ),
            (
                "the configuration attachment, which binds the configuration alone",
                "PutFunctionCodeSigningConfig",
                ::serde_json::json!({
                    "functionName": "ledger",
                    "codeSigningConfigArn": configuration,
                }),
                crate::state::CODE_SIGNING_CONFIG_CONDITION_KEYS.to_vec(),
            ),
            (
                "a configuration update, which binds the placement alone",
                "UpdateFunctionConfiguration",
                ::serde_json::json!({ "functionName": "ledger" }),
                crate::state::VPC_CONFIG_CONDITION_KEYS.to_vec(),
            ),
            (
                "a read, which binds neither",
                "GetFunction",
                ::serde_json::json!({ "functionName": "ledger" }),
                Vec::new(),
            ),
        ];

        for (case, operation, document, modelled) in rows {
            let (context, published) = published_conditions(&engine, operation, &document);
            assert_eq!(
                published, modelled,
                "case {case:?}: expected the modelled keys {modelled:?}, got {published:?}"
            );
            for (key, _) in &context {
                assert!(
                    published.contains(&key.as_str()),
                    "case {case:?}: {key:?} must be one of the keys the call models, got \
                     {published:?}"
                );
            }
        }
    }

    /// RULE: the placement a request asks for is read off its own `VpcConfig` member, one id
    /// per entry of each list, and a request that asks for no attachment names none.
    #[test]
    fn the_placement_read_is_the_one_the_request_asks_for() {
        let document = ::serde_json::json!({
            "functionName": "ledger",
            "vpcConfig": {
                "subnetIds": ["subnet-0a1b2c3d4e5f60718", "subnet-0a1b2c3d4e5f60719"],
                "securityGroupIds": ["sg-0a1b2c3d4e5f60718"],
            },
        });
        let requested = requested_vpc_config(&document).expect("the request binds a placement");
        assert_eq!(
            requested.subnet_ids.as_deref(),
            Some(
                [
                    "subnet-0a1b2c3d4e5f60718".to_string(),
                    "subnet-0a1b2c3d4e5f60719".to_string()
                ]
                .as_slice()
            ),
            "case \"two subnets\": expected both ids, got {:?}",
            requested.subnet_ids
        );
        assert_eq!(
            requested.security_group_ids.as_deref(),
            Some(["sg-0a1b2c3d4e5f60718".to_string()].as_slice()),
            "case \"one group\": expected the id named, got {:?}",
            requested.security_group_ids
        );
        let none = requested_vpc_config(&::serde_json::json!({ "functionName": "ledger" }));
        assert!(
            none.is_none(),
            "case \"no attachment at all\": expected no placement, got {none:?}"
        );
    }
}
