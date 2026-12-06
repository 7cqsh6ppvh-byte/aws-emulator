// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arm of `AWS::MSK::ClusterPolicy`: the resource-based policy an
//! Amazon MSK cluster carries, attached in Amazon MSK itself.
//!
//! One file of [`super::super`]'s per-type arms, dispatched to by its `Provisioner`, beside
//! the two `AWS::MSK::*` CLUSTER arms in [`super::databases_and_networks`] and the
//! CONFIGURATION arm in [`super::msk_configuration`] — a concern of its own because this
//! resource is not an entity of that service at all: `PutClusterPolicy` takes the ARN of the
//! cluster the policy is ON and the document itself, `GetClusterPolicy` reports it back and
//! `DeleteClusterPolicy` takes it off, all three bound to the one cluster's policy URI.
//!
//! The resource IS the attachment, so the cluster it is on is this type's identity — the
//! `ClusterArn` its declaration states, which [`super::super::template::declared_name_property`]
//! reads out of the declaration — the put is its create and its update alike, and what it
//! publishes is the VERSION Amazon MSK holds the attached policy at rather than an identifier
//! of its own.
//!
//! (`smithy_query(query="operation",
//! operation="PutClusterPolicy,GetClusterPolicy,DeleteClusterPolicy",
//! model_path="services/service-com-amazonaws-kafka-kafka/smithy-model/\
//! com-amazonaws-kafka-kafka.json")`.)

use super::*;

/// The URI all three cluster-policy operations are bound to: `PUT
/// /v1/clusters/{ClusterArn}/policy` attaches the document, `GET` on it reports the attached
/// one and `DELETE` takes it off.
///
/// The ARN goes into the URI percent-encoded, as a non-greedy `@httpLabel` is sent, so its
/// `:` and `/` cannot address a different operation.
pub(crate) fn msk_cluster_policy_uri(cluster_arn: &str) -> String {
    format!(
        "{MSK_CLUSTERS_URI}/{}/policy",
        percent_encoded(cluster_arn)
    )
}

/// The property that names the cluster an `AWS::MSK::ClusterPolicy` is attached to, which is
/// also this resource's own identity ("Ref returns the cluster ARN", the type's primary
/// identifier), and the property that carries the document.
pub(crate) const MSK_CLUSTER_POLICY_CLUSTER_ARN: &str = "ClusterArn";
const MSK_CLUSTER_POLICY_DOCUMENT: &str = "Policy";

/// Every property of `AWS::MSK::ClusterPolicy`, in the spellings that type publishes: a
/// declaration carrying anything else asks for something this arm does not apply, which
/// [`refuse_unmapped_properties`] refuses rather than report a policy attached with less than
/// the declaration asked for. (`CurrentVersion` is not among them: the type's schema marks it
/// read-only — it is what the attachment PUBLISHES, not something a template states.)
const MSK_CLUSTER_POLICY_PROPERTIES: &[&str] =
    &[MSK_CLUSTER_POLICY_CLUSTER_ARN, MSK_CLUSTER_POLICY_DOCUMENT];

/// The one `Fn::GetAtt` attribute the type publishes: the version Amazon MSK holds the
/// attached policy at, which only that service can mint — it is the optimistic lock a later
/// replacement of the policy has to quote back.
pub(crate) const MSK_CLUSTER_POLICY_CURRENT_VERSION: &str = "CurrentVersion";

/// The members the put carries and the one its answer reports, each spelled as Amazon MSK's
/// own model spells it on the wire (`PutClusterPolicyRequest$Policy`'s `jsonName: policy`,
/// `CurrentVersion`'s `jsonName: currentVersion`).
const MSK_POLICY_MEMBER: &str = "policy";
const MSK_CURRENT_VERSION_MEMBER: &str = "currentVersion";

/// Attach the policy an `AWS::MSK::ClusterPolicy` declares to the cluster its `ClusterArn`
/// names, so a client that deployed the stack reads the grant back through that service's own
/// `GetClusterPolicy` rather than being told the cluster carries none.
///
/// One `PutClusterPolicy` is this type's create AND its update: that call "creates or updates
/// the MSK cluster policy specified by the cluster Amazon Resource Name (ARN) in the request",
/// so a changed document reaches the cluster the policy is on rather than replacing the
/// attachment. The version is the OPTIMISTIC LOCK over the one policy a cluster carries — a
/// put that would replace a stored policy has to quote the version it is at, and a first
/// attachment quotes none — so the version the cluster is at NOW is read first
/// ([`msk_cluster_policy_of`]) and quoted where there is one.
///
/// The declared document may be an inline object or the JSON text of one, which is
/// [`document_text`]'s rule, shared with the IAM, Amazon SQS and Amazon S3 policy arms; a
/// declaration carrying none describes no policy that could be attached, so it is refused here
/// rather than sent as a request Amazon MSK would have to reject. VALUES are otherwise
/// untouched, and that service's own reading of the document is what ADMITS it: a document it
/// refuses leaves the resource `CREATE_FAILED` and the stack rolled back rather than a grant
/// nothing holds.
///
/// What is reported back is the cluster ARN as the resource's identity — the declaration's own
/// value, which the deployment has by then re-pointed at the ARN Amazon MSK minted for a
/// cluster of the same stack — and the version that service answered as the type's one
/// published attribute.
pub(crate) async fn put_msk_cluster_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, MSK_CLUSTER_POLICY_PROPERTIES)?;
    let cluster_arn = msk_policy_cluster_arn(resource, declared)?;
    let document = declared
        .get(MSK_CLUSTER_POLICY_DOCUMENT)
        .and_then(document_text)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| Refusal {
            code: MISSING_PROPERTY_CODE.to_string(),
            message: format!("{} declares no Policy", resource.resource_type),
        })?;
    let mut request = Map::new();
    request.insert(MSK_POLICY_MEMBER.to_string(), Value::String(document));
    if let Some(carried) = msk_cluster_policy_of(ctx, region, &cluster_arn).await? {
        if let Some(version) = carried
            .get(MSK_CURRENT_VERSION_MEMBER)
            .and_then(scalar_text)
        {
            request.insert(MSK_CURRENT_VERSION_MEMBER.to_string(), Value::String(version));
        }
    }
    let reported = call_rest_json(
        ctx,
        MSK_SIGNING_NAME,
        region,
        "PUT",
        &msk_cluster_policy_uri(&cluster_arn),
        Some(&Value::Object(request)),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    if let Some(version) = reported
        .get(MSK_CURRENT_VERSION_MEMBER)
        .and_then(scalar_text)
    {
        attributes.insert(MSK_CLUSTER_POLICY_CURRENT_VERSION.to_string(), version);
    }
    Ok(Created {
        physical_resource_id: Some(cluster_arn),
        attributes,
    })
}

/// The cluster the policy is attached to: the `ClusterArn` the declaration states, and
/// otherwise the resource's own identity, which the naming rules read out of that same
/// property.
///
/// A declaration naming no cluster describes no attachment that could be made — the property
/// is REQUIRED — so it is refused here rather than sent as a request Amazon MSK would have to
/// reject.
fn msk_policy_cluster_arn(
    resource: &StoredResource,
    declared: &Value,
) -> Result<String, Refusal> {
    declared
        .get(MSK_CLUSTER_POLICY_CLUSTER_ARN)
        .and_then(scalar_text)
        .filter(|arn| !arn.is_empty())
        .or_else(|| {
            Some(resource.physical_resource_id.clone()).filter(|arn| !arn.is_empty())
        })
        .ok_or_else(|| Refusal {
            code: MISSING_PROPERTY_CODE.to_string(),
            message: format!("{} declares no ClusterArn", resource.resource_type),
        })
}

/// The policy the cluster carries NOW, as `GetClusterPolicy` reports it — the document and the
/// version it is at — or `None` where it carries none.
///
/// A cluster Amazon MSK holds no policy for is answered `NotFoundException`, which that
/// service also answers for a well-formed cluster ARN it holds no cluster for: either way
/// there is no attachment, which is what `None` reports. Judged on the error CODE, never on a
/// message, which carries the request's own ARN; only another refusal leaves the question
/// unanswered.
pub(crate) async fn msk_cluster_policy_of(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    cluster_arn: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json(
        ctx,
        MSK_SIGNING_NAME,
        region,
        "GET",
        &msk_cluster_policy_uri(cluster_arn),
        None,
    )
    .await
    {
        Ok(answer) => Ok(Some(answer)),
        Err(refusal) if refusal.code == MSK_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The attachment as Amazon MSK reports it, for drift detection: the cluster the policy is on
/// and the document it carries, under the type's own property names.
///
/// The resource's configuration is the document that cluster holds, so the actual
/// configuration is read from that service's own `GetClusterPolicy`. A cluster carrying no
/// policy — or one that service no longer holds — has no attachment left, which is the
/// `DELETED` drift status; a document it carries is reported as the policy's text, which
/// [`super::super::drift`] compares against the declared object by parsing it.
pub(crate) async fn describe_msk_cluster_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(carried) = msk_cluster_policy_of(ctx, region, physical_resource_id).await? else {
        return Ok(None);
    };
    let Some(document) = carried.get(MSK_POLICY_MEMBER).and_then(scalar_text) else {
        return Ok(None);
    };
    let mut reported = Map::new();
    reported.insert(
        MSK_CLUSTER_POLICY_CLUSTER_ARN.to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    reported.insert(
        MSK_CLUSTER_POLICY_DOCUMENT.to_string(),
        Value::String(document),
    );
    Ok(Some(Value::Object(reported)))
}

/// Remove the policy a stack attached, from the cluster its physical id names — which is the
/// state the delete asks for.
///
/// A cluster carrying no policy, and a cluster ARN Amazon MSK holds nothing for, are each
/// already in that state: both are that service's `NotFoundException`, judged on the error
/// CODE and never on a message that carries the request's own ARN.
pub(crate) async fn delete_msk_cluster_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_rest_json(
        ctx,
        MSK_SIGNING_NAME,
        region,
        "DELETE",
        &msk_cluster_policy_uri(physical_resource_id),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == MSK_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}
