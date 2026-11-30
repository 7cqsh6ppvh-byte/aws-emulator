// SPDX-License-Identifier: CC0-1.0

//! The subnets the ACCOUNT has, as the service that owns them reports them: what a create
//! carrying a VPC configuration resolves its `SubnetIds` against.
//!
//! A subnet is not a resource of this service: it is Amazon EC2's. A client builds its
//! network with `ec2:CreateVpc`/`ec2:CreateSubnet`, or uses the default VPC EC2 materialises
//! for every Region of the account, and then names those subnets in `VpcOptions$SubnetIds`
//! ("A list of subnet IDs associated with the VPC endpoint") or in
//! `PipelineEndpointVpcOptions$SubnetIds` ("A list of subnet IDs where the pipeline endpoint
//! network interfaces are created"). So EC2 is the ONE answer to "which subnets does the
//! account have", and an identifier a request names is resolved there and nowhere else —
//! reached the way any emulated service reaches another, through the in-process callback
//! ([`smithy_server_runtime::OperationContext::callback`]), so this crate names no other
//! service's crate and nothing leaves this process.
//!
//! An identifier the owner of subnets reports no subnet for is INVALID INPUT: the service
//! could not describe the subnet the request asked it to place network interfaces in, so the
//! call is refused with the modelled `ValidationException` (HTTP 400) worded by
//! [`subnets_cannot_be_described`], before any resource the request names is looked up and
//! before anything is stored. It is not a missing RESOURCE: the resource an operation of this
//! service looks up is the pipeline its ARN names, and that lookup is what answers
//! `ResourceNotFoundException`.
//!
//! This service keeps NOTHING of a subnet — neither a pipeline's `VpcEndpoint` nor a
//! `PipelineEndpoint` reports a VPC or an Availability Zone of its own — so it only GATES on
//! what EC2 answered, and the reading `services/common/src/network.rs` gives that case is the
//! one applied here: a hop that could not be made at all is evidence of nothing, so it
//! refuses nothing and says so at `warn`, and the refusals that ARE served are the ones EC2's
//! answer grounds. Nothing is cached: a subnet created a moment ago resolves at once, and one
//! that was deleted stops resolving at once.

use std::collections::HashSet;

/// The `DescribeSubnets` filter that selects subnets BY ID (`subnet-id`, listed by that
/// operation's own `Filters` documentation).
///
/// A filter is what asks the question rather than `SubnetIds`: an identifier the account has
/// no subnet for is then an absent row instead of a failure of the whole call, so every
/// identifier the request named is resolved against what EC2 does hold and the refusal can
/// name each one that resolved to nothing.
const SUBNET_ID_FILTER: &str = "subnet-id";

/// The most subnet identifiers ONE hop asks about, as values of one `subnet-id` filter.
///
/// The owner evaluates a filter against every subnet the account stores, so a hop costs
/// (identifiers asked x subnets stored): this caps the first factor, so one hop costs a
/// constant times what the account stores rather than something the request chooses. Both
/// modelled `SubnetIds` lists are `@length(1, 12)` and that bound is enforced before a
/// handler runs, so a create fits in one hop whatever the body carries.
const SUBNET_IDS_PER_HOP: usize = 64;

/// How the service states that the subnets a request named could not be described: the fixed
/// text, then the identifiers it could not resolve, in the order the request listed them.
///
/// The identifiers are the only variable part, copied out of the request verbatim, so a
/// caller can tell which of the subnets it named the service could not describe.
pub fn subnets_cannot_be_described(subnet_ids: &[String]) -> String {
    format!("Unable to describe subnets provided: {}", subnet_ids.join(", "))
}

/// An AWS SDK client for EC2 over the in-process callback into this same emulator.
///
/// `region` is the request's own signing region, so the question is asked in the Region the
/// caller addressed. The endpoint URL is only the address the callback's transport routes on
/// IN PROCESS: no socket is opened, no name is resolved and nothing leaves this process. The
/// credentials are the callback's, which sign this in-process hop and never appear in a
/// response.
///
/// The Region a request is signed for is CALLER-SUPPLIED text and here it ends up in an
/// endpoint URL's authority, so it is read as a Region LABEL
/// (`service_common::arn::region_label`, the one place this tree states that grammar) instead
/// of being interpolated as given: `None` for a value that would name an authority the caller
/// chose rather than the peer service this emulator asks.
fn ec2(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Option<::aws_sdk_ec2::Client> {
    let region = ::service_common::arn::region_label(region)?;
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_ec2::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://ec2.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client is
        // not given. The same goes for caching the identity: the credentials the callback
        // hands over are used directly.
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    Some(::aws_sdk_ec2::Client::from_conf(config))
}

/// What the owner of subnets answered about the identifiers one request named.
enum Answer {
    /// EC2 could not be asked at all — evidence of nothing, so nothing is refused for it.
    NotAsked,
    /// The identifiers EC2 reported a subnet for, out of the ones it was asked about.
    Held(HashSet<String>),
}

/// Ask EC2 which of `subnet_ids` the account has in `region`, in hops of at most
/// [`SUBNET_IDS_PER_HOP`] identifiers.
async fn account_subnets(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    subnet_ids: &[&str],
) -> Answer {
    let Some(client) = ec2(ctx, region) else {
        ::tracing::warn!("the request names no Region label, so EC2 cannot be asked");
        return Answer::NotAsked;
    };
    let mut held: HashSet<String> = HashSet::new();
    for chunk in subnet_ids.chunks(SUBNET_IDS_PER_HOP) {
        let by_id = ::aws_sdk_ec2::types::Filter::builder()
            .name(SUBNET_ID_FILTER)
            .set_values(Some(chunk.iter().map(|id| (*id).to_string()).collect()))
            .build();
        match client.describe_subnets().filters(by_id).send().await {
            Ok(output) => held.extend(
                output
                    .subnets()
                    .iter()
                    .filter_map(|subnet| subnet.subnet_id().map(str::to_string)),
            ),
            Err(error) => {
                // At `warn`: this gate refuses nothing on silence, so a deployment where the
                // hop fails admits a VPC configuration the account's network does not
                // support, and that is worth seeing. One failed hop ends the question: a
                // partial answer would refuse an identifier for not being in a page nobody
                // read.
                ::tracing::warn!(
                    %region,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "the subnets a create named could not be resolved against EC2"
                );
                return Answer::NotAsked;
            }
        }
    }
    Answer::Held(held)
}

/// The identifiers of `subnet_ids` the owner of subnets reports NO subnet for, in the order
/// the request listed them and without repeats — empty for a list every identifier of which
/// resolves, and empty when EC2 could not be asked at all (see this module's documentation).
///
/// Asked BEFORE the resource a request names is looked up and before anything is stored, by
/// every operation that takes a VPC configuration, so one subnet list is resolved the same way
/// whichever of them was called. Call it with NO state guard held — it awaits.
///
/// Deduplicated, so naming one subnet twice costs one resolution, and bounded by
/// [`SUBNET_IDS_PER_HOP`] identifiers per hop.
pub async fn undescribable_subnets(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    subnet_ids: &[String],
) -> Vec<String> {
    let mut distinct: Vec<&str> = Vec::with_capacity(subnet_ids.len());
    let mut seen: HashSet<&str> = HashSet::new();
    for subnet_id in subnet_ids {
        if seen.insert(subnet_id.as_str()) {
            distinct.push(subnet_id.as_str());
        }
    }
    if distinct.is_empty() {
        return Vec::new();
    }
    let Answer::Held(held) = account_subnets(ctx, region, &distinct).await else {
        return Vec::new();
    };
    distinct
        .into_iter()
        .filter(|subnet_id| !held.contains(*subnet_id))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::subnets_cannot_be_described;

    /// RULE: the refusal is the fixed text followed by the identifiers that could not be
    /// described, in the order the request listed them.
    #[test]
    fn the_refusal_names_the_subnets_it_could_not_describe() {
        // (case, the identifiers that resolved to nothing, the message)
        let rows: Vec<(&str, Vec<&str>, &str)> = vec![
            (
                "one identifier",
                vec!["subnet-0a1b2c3d"],
                "Unable to describe subnets provided: subnet-0a1b2c3d",
            ),
            (
                "an identifier of the longer published form",
                vec!["subnet-0a1b2c3d4e5f6a7b8"],
                "Unable to describe subnets provided: subnet-0a1b2c3d4e5f6a7b8",
            ),
            (
                "two identifiers, in the order the request listed them",
                vec!["subnet-0a1b2c3d", "subnet-00112233"],
                "Unable to describe subnets provided: subnet-0a1b2c3d, subnet-00112233",
            ),
        ];
        for (case, named, expected) in rows {
            let named: Vec<String> = named.iter().map(ToString::to_string).collect();
            let message = subnets_cannot_be_described(&named);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}
