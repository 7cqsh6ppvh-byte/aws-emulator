// SPDX-License-Identifier: CC0-1.0

//! The NETWORK the ACCOUNT has, as the service that owns it reports it, for the one
//! resource of this service that is placed in that network: a `VpcLink`.
//!
//! Neither a subnet nor a security group is a resource of this service: both are Amazon
//! EC2's. A client builds its network with `ec2:CreateVpc`/`ec2:CreateSubnet`/
//! `ec2:CreateSecurityGroup`, or uses the default VPC EC2 materialises for every Region of
//! the account, and then names those resources in `CreateVpcLink$SubnetIds` ("A list of
//! subnet IDs to include in the VPC link") and `CreateVpcLink$SecurityGroupIds` ("A list of
//! security group IDs for the VPC link"). So EC2 is the ONE answer to "which subnets and
//! security groups does the account have", and an identifier a request names is resolved
//! there and nowhere else — reached the way any emulated service reaches another, through
//! the in-process callback ([`smithy_server_runtime::OperationContext::callback`]), so this
//! crate names no other service's crate and nothing leaves the process.
//!
//! A VPC link puts one elastic network interface in each subnet it names and applies the
//! security groups it names to those interfaces, and an interface and the groups applied to
//! it live in ONE VPC. So a create has three things to resolve: that the account HAS every
//! identifier named, that the subnets named agree on the VPC the link's interfaces go in,
//! and that every security group named belongs to that same VPC.
//!
//! This service keeps NOTHING of a subnet or of a security group — a `VpcLink` reports no
//! VPC and no Availability Zone of its own — so it only GATES on what EC2 answered, and the reading
//! `services/common/network.rs` gives that case is the one applied here: a hop that could
//! not be made at all is evidence of nothing, so it refuses nothing and says so at `warn`,
//! and the refusals that ARE served are the ones EC2's answer grounds. Nothing is cached:
//! a subnet or group created a moment ago resolves at once, and one that was deleted stops
//! resolving at once.
//!
//! ## Why the client the questions below go over is built in this crate
//!
//! `services/common/src/network.rs` states this contract for every service that places a
//! resource in a subnet, and it is DELIBERATELY documentation-only: "it exports nothing,
//! because the one source it names is another emulated SERVICE rather than a function this
//! crate could hold". A per-crate client is this tree's convention — every service that asks
//! EC2 anything builds its own (`fsx`'s `src/state/ec2_subnets.rs`,
//! `licensemanagerusersubscriptions`'s `src/state/ec2_fleet.rs`, `kafka`'s
//! `src/state/network.rs`, `eks`, `opensearch`, `elasticloadbalancingv2`, …) — because each
//! asks a different question and takes its own reading of silence: one that PLACES a resource
//! and reports the subnet's VPC and zone fails closed, while one that only gates, as this
//! module does, refuses nothing on silence. Hoisting the builder would also put the EC2 SDK
//! and the server runtime behind `services/common`, which every service crate links. What is
//! shared is already shared: the Region-label grammar (`service_common::arn::region_label`)
//! and the contract document itself. This crate's own copy of it lives beside this module, in
//! [`super::network`], so the questions below read as questions rather than as client
//! configuration.

use std::collections::{HashMap, HashSet};

use super::network::ec2;

/// The most identifiers ONE hop asks about.
///
/// The owner resolves every identifier a read names against the resources the account
/// stores, so a hop costs (identifiers asked x resources stored): this caps the first
/// factor, so ONE hop costs a constant times what the account stores rather than something
/// the request chooses.
const IDS_PER_HOP: usize = 64;

/// The most DISTINCT subnet identifiers one create resolves at all, which caps how many hops
/// of [`IDS_PER_HOP`] a request can ask for.
///
/// `SubnetIdList` is an unconstrained list in the model
/// (`smithy_query(query="shape", shape="SubnetIdList")`), so without this the PRODUCT a
/// create costs — identifiers resolved x subnets the account stores, one in-process hop per
/// [`IDS_PER_HOP`] identifiers — would be bounded only by how large a body the caller
/// sends. Both factors are therefore capped by constants BEFORE the first hop is made: the
/// reading `licensemanagerusersubscriptions`'s `src/state/ec2_fleet.rs` applies to the same
/// question, down to the same bound.
///
/// It is THIS EMULATOR's own server-side bound on the work one call costs, not an AWS quota,
/// and it is orders of magnitude above any network a VPC link is placed in, which holds one
/// subnet per Availability Zone.
pub const MAX_SUBNET_IDS_RESOLVED: usize = 1_000;

/// The most DISTINCT security-group identifiers one create resolves at all.
///
/// `SecurityGroupIdList` is an unconstrained list in the model
/// (`smithy_query(query="shape", shape="SecurityGroupIdList")`) exactly as `SubnetIdList`
/// is, so the same server-side bound on the work one call costs applies to it, and it is
/// stated as that one bound so the two cannot drift apart.
pub const MAX_SECURITY_GROUP_IDS_RESOLVED: usize = MAX_SUBNET_IDS_RESOLVED;

/// The SERVICE whose refusal a relayed message names, as the AWS SDK whose exception API
/// Gateway relays names Amazon EC2.
const EC2_SERVICE_NAME: &str = "AmazonEC2";

/// The input members whose identifiers this module resolves, as `CreateVpcLink` names them
/// (`CreateVpcLink$SubnetIds`, `CreateVpcLink$SecurityGroupIds`) — what a refusal of one of
/// them points the caller at.
const SUBNET_IDS_MEMBER: &str = "SubnetIds";
const SECURITY_GROUP_IDS_MEMBER: &str = "SecurityGroupIds";

/// The prefix of every EC2 error code that says a value names no subnet of the account:
/// `InvalidSubnetID.NotFound` for an id no subnet carries, `InvalidSubnetID.Malformed` for a
/// value that is not a subnet id at all. Both say the same thing about a placement, and
/// nothing else EC2 can answer here is evidence about the subnets the request named.
const SUBNET_ID_REFUSAL_PREFIX: &str = "InvalidSubnetID.";

/// The EC2 code for an id the account holds no subnet for.
const SUBNET_ID_NOT_FOUND: &str = "InvalidSubnetID.NotFound";

/// The prefixes of every EC2 error code that says a value names no security group of the
/// account: `InvalidGroup.NotFound` for an id no group carries, `InvalidGroupId.Malformed`
/// for a value that is not a group id at all. Both say the same thing about the groups a
/// link's interfaces would carry, and nothing else EC2 can answer here is evidence about
/// the groups the request named.
const SECURITY_GROUP_REFUSAL_PREFIXES: &[&str] = &["InvalidGroup.", "InvalidGroupId."];

/// The EC2 code for an id the account holds no security group for.
const SECURITY_GROUP_NOT_FOUND: &str = "InvalidGroup.NotFound";

/// The HTTP status EC2 refuses a bad subnet id with, for a refusal that reached this service
/// without one to read.
const EC2_REFUSAL_STATUS: u16 = 400;

/// The header AWS reports the id of the request a response answers in, read off EC2's own
/// refusal so the relayed sentence names the request EC2 refused.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// How a refusal names a subnet the account has none of under that id: the sentence the
/// service that OWNS subnets states for an id it does not hold, built from the id the
/// REQUEST sent.
///
/// It is the message EC2 itself answers with, so a caller reads the same fact however it
/// reached the lookup; [`relayed_ec2_refusal`] is what wraps it the way API Gateway reports
/// a refusal it got from another service.
pub fn subnet_does_not_exist_message(subnet_id: &str) -> String {
    format!("The subnet ID '{subnet_id}' does not exist")
}

/// How a refusal names a security group the account has none of under that id: the sentence
/// the service that OWNS security groups states for an id it does not hold, built from the
/// id the REQUEST sent.
///
/// It is the message EC2 itself answers with, the way [`subnet_does_not_exist_message`] is
/// for a subnet; [`relayed_ec2_refusal`] is what wraps it as API Gateway reports a refusal
/// it got from another service.
pub fn security_group_does_not_exist_message(group_id: &str) -> String {
    format!("The security group '{group_id}' does not exist")
}

/// How API Gateway states a refusal ANOTHER AWS service answered it: that service's own
/// sentence, then the bracketed clause naming who refused, with what status, under which
/// error code, and the id of the request that was refused.
///
/// A VPC link's subnets are resolved by calling Amazon EC2, so a create naming a subnet the
/// account does not have is refused BY EC2 — and what API Gateway reports is that exception
/// as its SDK renders it, which is this form down to the trailing `Proxy: null`. Every
/// variable part comes from EC2's own answer.
fn relayed_ec2_refusal(message: &str, status: u16, code: &str, request_id: &str) -> String {
    format!(
        "{message} (Service: {EC2_SERVICE_NAME}; Status Code: {status}; Error Code: {code}; \
         Request ID: {request_id}; Proxy: null)"
    )
}

/// The sentence a create is refused with when the subnets it names do not agree on a VPC.
///
/// A VPC link's network interfaces are created in one VPC, so a list spanning two of them
/// describes no placement at all; this is API Gateway's own sentence for that refusal, which
/// it decides itself rather than relaying.
pub const SUBNETS_NOT_IN_ONE_VPC_MESSAGE: &str = "All subnets provided should be in the same VPC";

/// The sentence a create is refused with when the security groups it names do not belong to
/// the VPC its subnets place the link's interfaces in.
///
/// A security group is scoped to one VPC (`SecurityGroup$VpcId`) and the groups a link names
/// are applied to the interfaces its subnets put in that VPC, so a group of another VPC
/// could never be applied to them; this is API Gateway's own sentence for that refusal,
/// which it decides itself rather than relaying. It is a DIFFERENT refusal from
/// [`SUBNETS_NOT_IN_ONE_VPC_MESSAGE`], which is the one for subnets that do not agree among
/// themselves, and each keeps its own wording.
pub const SUBNETS_AND_GROUPS_NOT_IN_ONE_VPC_MESSAGE: &str =
    "All subnets and security groups should be in the same VPC";

/// How a request naming more distinct identifiers in `member` than this emulator resolves is
/// refused: the member and the bound it broke, in this service's own "Invalid value for …"
/// grammar, with `plural` naming the resources that were asked about. The bound is the
/// emulator's own — see [`MAX_SUBNET_IDS_RESOLVED`].
fn too_many_ids_message(member: &str, plural: &str, bound: usize, named: usize) -> String {
    format!(
        "Invalid value for {member}: at most {bound} {plural} may be specified in one \
         request, got {named}."
    )
}

/// What the owner of the account's network answered about the identifiers one request named.
enum Answer {
    /// EC2 could not be asked at all, or answered something that is not about these
    /// identifiers — evidence of nothing.
    NotAsked,
    /// Every resource asked about, by identifier, with the VPC EC2 reports for each. One it
    /// reports without a VPC of its own carries `None`.
    Held(HashMap<String, Option<String>>),
    /// EC2 REFUSED the read because one of the identifiers names no resource of the account:
    /// its message, as API Gateway relays it.
    Refused(String),
}

/// Ask EC2 about `subnet_ids`, in hops of at most [`IDS_PER_HOP`] identifiers.
///
/// The identifiers go in `SubnetIds` rather than in a `subnet-id` filter, because that is
/// the read whose answer GROUNDS a refusal: "an id that names no subnet of the account IN
/// THIS REGION is an error, not an absent row" (`DescribeSubnets$SubnetIds`), so EC2 itself
/// decides that an identifier names nothing and states the sentence for it, and this service
/// relays that answer instead of wording a fact it did not resolve.
async fn account_subnets(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    subnet_ids: &[&str],
) -> Answer {
    use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

    let Some(client) = ec2(ctx, region) else {
        ::tracing::warn!("the request names no Region label, so EC2 cannot be asked");
        return Answer::NotAsked;
    };
    let mut held: HashMap<String, Option<String>> = HashMap::new();
    for chunk in subnet_ids.chunks(IDS_PER_HOP) {
        let asked = chunk.iter().map(|id| (*id).to_string()).collect();
        let error = match client
            .describe_subnets()
            .set_subnet_ids(Some(asked))
            .send()
            .await
        {
            Ok(output) => {
                held.extend(output.subnets().iter().filter_map(|subnet| {
                    Some((
                        subnet.subnet_id()?.to_string(),
                        subnet.vpc_id().map(str::to_string),
                    ))
                }));
                continue;
            }
            Err(error) => error,
        };
        let refused = error.as_service_error();
        let code = refused
            .and_then(ProvideErrorMetadata::code)
            .unwrap_or_default();
        if code.starts_with(SUBNET_ID_REFUSAL_PREFIX) {
            // EC2 worded this refusal around the identifier it would not resolve, so the
            // sentence it stated is the one relayed: it is what names that id to the
            // caller. A refusal that carried no sentence is still that refusal, and EC2
            // words it around ONE identifier, so the relay names the first of the ones this
            // read asked about rather than inventing a sentence listing several.
            let message = refused
                .and_then(ProvideErrorMetadata::message)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    subnet_does_not_exist_message(chunk.first().copied().unwrap_or_default())
                });
            let status = error
                .raw_response()
                .map_or(EC2_REFUSAL_STATUS, |response| response.status().as_u16());
            // The id of the refused request is EC2's own, read off the answer it refused
            // with; a refusal that carried none is still a refusal, so the relay names this
            // request by an id of its own instead.
            let request_id = error
                .raw_response()
                .and_then(|response| response.headers().get(REQUEST_ID_HEADER))
                .map(str::to_string)
                .unwrap_or_else(::service_common::query_error_envelope::new_request_id);
            return Answer::Refused(relayed_ec2_refusal(&message, status, code, &request_id));
        }
        // At `warn`: this gate refuses nothing on silence, so a deployment where the hop
        // fails admits a VPC link the account's network does not support, and that is worth
        // seeing. One failed hop ends the question: a partial answer would refuse an
        // identifier for not being in a page nobody read.
        ::tracing::warn!(
            %region,
            error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
            "the subnets a VPC link named could not be resolved against EC2"
        );
        return Answer::NotAsked;
    }
    Answer::Held(held)
}

/// Resolve the whole NETWORK a `CreateVpcLink` names against what the account has in
/// `region`: every subnet its interfaces go in, every security group those interfaces
/// carry, and the one VPC all of them belong to.
///
/// `Ok(())` for a request every one of whose identifiers the account has, all in one VPC —
/// and for one EC2 could not be asked about at all, which is evidence of nothing (see this
/// module's documentation). `Err` carries the message for the operation's
/// `BadRequestException`.
///
/// The subnets are resolved FIRST, because they are what decides which VPC the link's
/// interfaces are created in: the groups are then held to that VPC.
pub async fn resolve_vpc_link_network(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    subnet_ids: &[String],
    security_group_ids: &[String],
) -> Result<(), String> {
    let placement = resolve_vpc_link_subnets(ctx, region, subnet_ids).await?;
    resolve_vpc_link_security_groups(ctx, region, security_group_ids, placement.as_deref()).await
}

/// Resolve every `SubnetIds` identifier a `CreateVpcLink` names against the subnets the
/// account has in `region`, and require them to agree on one VPC.
///
/// `Ok` carries the VPC the link's interfaces are created in: the one those subnets agree
/// on, and `None` where there is no such answer — a list EC2 could not be asked about at
/// all, one it reported no VPC for, or no subnet named. `Err` carries the message for the
/// operation's `BadRequestException`: EC2's own refusal of the identifier it could not
/// resolve, relayed as API Gateway reports one ([`relayed_ec2_refusal`]), or — when every
/// identifier resolved — that the subnets span more than one VPC.
///
/// Deduplicated, so naming one subnet twice costs one resolution and is one subnet. BOUNDED
/// BY CONSTANTS, not by the request: at most [`MAX_SUBNET_IDS_RESOLVED`] distinct identifiers
/// are resolved at all, in hops of at most [`IDS_PER_HOP`] each, so both factors of
/// the owner's matching cost are capped before the first hop is made, and a request past that
/// cap is refused instead of turned into hops.
async fn resolve_vpc_link_subnets(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    subnet_ids: &[String],
) -> Result<Option<String>, String> {
    let distinct = distinct_ids(subnet_ids);
    if distinct.len() > MAX_SUBNET_IDS_RESOLVED {
        return Err(too_many_ids_message(
            SUBNET_IDS_MEMBER,
            "subnets",
            MAX_SUBNET_IDS_RESOLVED,
            distinct.len(),
        ));
    }
    if distinct.is_empty() {
        return Ok(None);
    }
    let held = match account_subnets(ctx, region, &distinct).await {
        Answer::Held(held) => held,
        Answer::Refused(message) => return Err(message),
        Answer::NotAsked => return Ok(None),
    };

    // Existence first, in the order the request named them: an identifier that names no
    // subnet of the account cannot be placed in, whatever the rest of the list says. EC2
    // refuses such a read outright, so this is the case where it answered a row set that
    // simply does not carry one of the identifiers asked about — the same fact, worded as
    // the refusal EC2 states for it.
    let mut vpcs: Vec<Option<&str>> = Vec::with_capacity(distinct.len());
    for subnet_id in &distinct {
        let Some(holder) = held.get(*subnet_id) else {
            // The owner answered a success for a read that NAMED this identifier, so its
            // own `DescribeSubnets` did not state the refusal it documents for one it holds
            // no subnet for; the fact is still the owner's, and this is the sentence it
            // words that fact with.
            ::tracing::warn!(
                %subnet_id,
                "the owner of subnets answered a success for a read that named this \
                 identifier and reported no subnet for it"
            );
            return Err(relayed_ec2_refusal(
                &subnet_does_not_exist_message(subnet_id),
                EC2_REFUSAL_STATUS,
                SUBNET_ID_NOT_FOUND,
                &::service_common::query_error_envelope::new_request_id(),
            ));
        };
        vpcs.push(holder.as_deref());
    }
    agree_on_one_vpc(&vpcs).map(|agreed| agreed.map(str::to_string))
}

/// The VPC every subnet EC2 reported a VPC for agrees on, `Err` when two of them name
/// different ones.
///
/// A subnet EC2 reports without a VPC of its own cannot disagree with anything, so it
/// decides nothing here, and a set EC2 reported no VPC for at all agrees on `None`.
fn agree_on_one_vpc<'a>(vpcs: &[Option<&'a str>]) -> Result<Option<&'a str>, String> {
    let mut agreed: Option<&str> = None;
    for holder in vpcs.iter().filter_map(|holder| *holder) {
        match agreed {
            None => agreed = Some(holder),
            Some(expected) if expected == holder => {}
            Some(_) => return Err(SUBNETS_NOT_IN_ONE_VPC_MESSAGE.to_string()),
        }
    }
    Ok(agreed)
}

/// Resolve every `SecurityGroupIds` identifier a `CreateVpcLink` names against the security
/// groups the account has in `region`, and require each to belong to `placement` — the VPC
/// the link's interfaces are created in.
///
/// `Ok(())` for a list every one of whose groups the account has in that VPC — and for one
/// EC2 could not be asked about at all. `Err` carries the message for the operation's
/// `BadRequestException`: EC2's own refusal of an identifier it holds no group for, relayed
/// as API Gateway reports one, or [`SUBNETS_AND_GROUPS_NOT_IN_ONE_VPC_MESSAGE`] for a group
/// of another VPC.
///
/// `placement` is `None` where the subnets settled on no VPC at all; the groups are then
/// held only to each other, since a link whose groups name two VPCs still describes no
/// placement. Deduplicated and bounded by constants exactly as the subnets are.
async fn resolve_vpc_link_security_groups(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    security_group_ids: &[String],
    placement: Option<&str>,
) -> Result<(), String> {
    let distinct = distinct_ids(security_group_ids);
    if distinct.len() > MAX_SECURITY_GROUP_IDS_RESOLVED {
        return Err(too_many_ids_message(
            SECURITY_GROUP_IDS_MEMBER,
            "security groups",
            MAX_SECURITY_GROUP_IDS_RESOLVED,
            distinct.len(),
        ));
    }
    if distinct.is_empty() {
        return Ok(());
    }
    let held = match account_security_groups(ctx, region, &distinct).await {
        Answer::Held(held) => held,
        Answer::Refused(message) => return Err(message),
        Answer::NotAsked => return Ok(()),
    };

    // EXISTENCE FIRST, over the whole list in the order the request named it, exactly as for
    // the subnets: an identifier that names no group of the account can be applied to no
    // interface, whatever the rest of the list says, so a list carrying both faults is
    // refused for the identifier that resolves to nothing rather than for the VPC.
    let mut vpcs: Vec<Option<&str>> = Vec::with_capacity(distinct.len());
    for group_id in &distinct {
        let Some(holder) = held.get(*group_id) else {
            // The owner answered a success for a read that NAMED this identifier and
            // reported no group for it, so its own `DescribeSecurityGroups` did not state
            // the refusal it documents for one it holds no group for; the fact is still the
            // owner's, and this is the sentence it words that fact with.
            ::tracing::warn!(
                %group_id,
                "the owner of security groups answered a success for a read that named this \
                 identifier and reported no group for it"
            );
            return Err(relayed_ec2_refusal(
                &security_group_does_not_exist_message(group_id),
                EC2_REFUSAL_STATUS,
                SECURITY_GROUP_NOT_FOUND,
                &::service_common::query_error_envelope::new_request_id(),
            ));
        };
        vpcs.push(holder.as_deref());
    }

    // Then the one VPC: the groups the account holds are compared against the VPC the
    // subnets placed the link in, and — where those settled on none — against each other. A
    // group EC2 reports without a VPC of its own cannot disagree with anything, so it decides
    // nothing here, which is the reading [`agree_on_one_vpc`] gives a subnet of none.
    let mut agreed = placement;
    for holder in vpcs.iter().filter_map(|holder| *holder) {
        match agreed {
            None => agreed = Some(holder),
            Some(expected) if expected == holder => {}
            Some(_) => return Err(SUBNETS_AND_GROUPS_NOT_IN_ONE_VPC_MESSAGE.to_string()),
        }
    }
    Ok(())
}

/// Ask EC2 about `security_group_ids`, in hops of at most [`IDS_PER_HOP`] identifiers.
///
/// The identifiers go in `GroupIds` rather than in a `group-id` filter, for the reason
/// [`account_subnets`] states for subnets: that is the read whose answer GROUNDS a refusal —
/// EC2 itself decides that an identifier names no group of the account in this Region and
/// states the sentence for it, and this service relays that answer instead of wording a fact
/// it did not resolve.
async fn account_security_groups(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    security_group_ids: &[&str],
) -> Answer {
    use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

    let Some(client) = ec2(ctx, region) else {
        ::tracing::warn!("the request names no Region label, so EC2 cannot be asked");
        return Answer::NotAsked;
    };
    let mut held: HashMap<String, Option<String>> = HashMap::new();
    for chunk in security_group_ids.chunks(IDS_PER_HOP) {
        let asked = chunk.iter().map(|id| (*id).to_string()).collect();
        let error = match client
            .describe_security_groups()
            .set_group_ids(Some(asked))
            .send()
            .await
        {
            Ok(output) => {
                held.extend(output.security_groups().iter().filter_map(|group| {
                    Some((
                        group.group_id()?.to_string(),
                        group.vpc_id().map(str::to_string),
                    ))
                }));
                continue;
            }
            Err(error) => error,
        };
        let refused = error.as_service_error();
        let code = refused
            .and_then(ProvideErrorMetadata::code)
            .unwrap_or_default();
        if SECURITY_GROUP_REFUSAL_PREFIXES
            .iter()
            .any(|prefix| code.starts_with(prefix))
        {
            // EC2 worded this refusal around the identifier it would not resolve, so the
            // sentence it stated is the one relayed, exactly as for a subnet it holds none
            // of; a refusal that carried no sentence is still that refusal, so the relay
            // names the first identifier this read asked about.
            let message = refused
                .and_then(ProvideErrorMetadata::message)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    security_group_does_not_exist_message(
                        chunk.first().copied().unwrap_or_default(),
                    )
                });
            let status = error
                .raw_response()
                .map_or(EC2_REFUSAL_STATUS, |response| response.status().as_u16());
            let request_id = error
                .raw_response()
                .and_then(|response| response.headers().get(REQUEST_ID_HEADER))
                .map(str::to_string)
                .unwrap_or_else(::service_common::query_error_envelope::new_request_id);
            return Answer::Refused(relayed_ec2_refusal(&message, status, code, &request_id));
        }
        // At `warn`, and refusing nothing, for the reason [`account_subnets`] states: one
        // failed hop ends the question rather than refusing an identifier for not being in
        // a page nobody read.
        ::tracing::warn!(
            %region,
            error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
            "the security groups a VPC link named could not be resolved against EC2"
        );
        return Answer::NotAsked;
    }
    Answer::Held(held)
}

/// The identifiers of `ids` in the order they were named, each once: naming one resource
/// twice costs one resolution and is one resource.
fn distinct_ids(ids: &[String]) -> Vec<&str> {
    let mut distinct: Vec<&str> = Vec::with_capacity(ids.len());
    let mut seen: HashSet<&str> = HashSet::new();
    for id in ids {
        if seen.insert(id.as_str()) {
            distinct.push(id.as_str());
        }
    }
    distinct
}

#[cfg(test)]
mod tests {
    use super::{agree_on_one_vpc, SUBNETS_NOT_IN_ONE_VPC_MESSAGE};

    /// One row of the table below: what EC2 reported for each subnet, and what the set is
    /// then resolved to.
    struct Row {
        case: &'static str,
        /// The VPC EC2 reported for each subnet, in the order the request named them.
        reported: Vec<Option<&'static str>>,
        /// The VPC they agree on — `Some(None)` for a set that agrees on none at all, and
        /// `None` for one that is refused.
        agreed: Option<Option<&'static str>>,
    }

    #[test]
    fn a_set_of_subnets_agrees_on_one_vpc_only_when_no_two_name_different_ones() {
        let rows: Vec<Row> = vec![
            Row {
                case: "no subnet at all",
                reported: vec![],
                agreed: Some(None),
            },
            Row {
                case: "one subnet",
                reported: vec![Some("vpc-0a1b2c3d")],
                agreed: Some(Some("vpc-0a1b2c3d")),
            },
            Row {
                case: "three subnets of one VPC",
                reported: vec![
                    Some("vpc-0a1b2c3d"),
                    Some("vpc-0a1b2c3d"),
                    Some("vpc-0a1b2c3d"),
                ],
                agreed: Some(Some("vpc-0a1b2c3d")),
            },
            Row {
                case: "a subnet EC2 reports no VPC for, beside one it does",
                reported: vec![None, Some("vpc-0a1b2c3d")],
                agreed: Some(Some("vpc-0a1b2c3d")),
            },
            Row {
                case: "only subnets EC2 reports no VPC for",
                reported: vec![None, None],
                agreed: Some(None),
            },
            Row {
                case: "two subnets of different VPCs",
                reported: vec![Some("vpc-0a1b2c3d"), Some("vpc-00112233")],
                agreed: None,
            },
            Row {
                case: "the disagreement in the last position of a longer list",
                reported: vec![
                    Some("vpc-0a1b2c3d"),
                    Some("vpc-0a1b2c3d"),
                    Some("vpc-00112233"),
                ],
                agreed: None,
            },
        ];
        for Row {
            case,
            reported,
            agreed,
        } in rows
        {
            let resolved = agree_on_one_vpc(&reported);
            match agreed {
                Some(agreed) => assert_eq!(
                    resolved,
                    Ok(agreed),
                    "case {case:?}: expected the agreed VPC {agreed:?}, got {resolved:?}"
                ),
                None => assert_eq!(
                    resolved,
                    Err(SUBNETS_NOT_IN_ONE_VPC_MESSAGE.to_string()),
                    "case {case:?}: expected the one-VPC sentence, got {resolved:?}"
                ),
            }
        }
    }
}
