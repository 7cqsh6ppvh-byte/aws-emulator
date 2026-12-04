// SPDX-License-Identifier: CC0-1.0

//! What the INTERNAL ZONES of the account's own managed RESOURCES answer a query asked inside
//! this VPC.
//!
//! A resource another service placed in a client subnet of the VPC — a broker node of a cluster,
//! a node of a replication group — is reached by the name that service's control plane published
//! for it, and the address behind that name is the one Amazon EC2 assigned the interface it
//! created. WHICH names those are and WHAT each one stands for are the OWNING service's facts, so
//! both are read out of the register that service records itself in
//! ([`::service_common::vpc_resource_names`]) at the instant the query is carried: a cluster that
//! has just grown a node is answered out of what that service holds now, and nothing of its
//! records is copied here.
//!
//! Those zones are the VPC's OWN, so what they answer is authoritative:
//!
//! * a name such a zone holds is answered with one `A` record per address the resource set behind
//!   it holds — so the name a whole set shares answers every one of them, and a per-resource name
//!   answers its own;
//! * a question about any OTHER record type is answered empty, which is a name that EXISTS
//!   carrying no record of that type;
//! * a name under one of those zones the owning service holds nothing under — a resource index
//!   the set does not have — is `NXDOMAIN`, which is what the zone's own authority establishes.
//!
//! A name no such zone covers is left to the resolver's own reading
//! ([`super::VpcAttachment::answered`]): the VPC's internal zone, then what a recursion can
//! establish from inside this process, which never leaves it — no query is forwarded to the DNS
//! of the HOST and no connection is opened to any other resolver, so a name nothing here holds is
//! answered as one this resolver could not answer rather than resolved elsewhere.
//!
//! Every address this answers with is an address of a plane THIS emulator serves: a client inside
//! the VPC opens its connection to it through the register of the planes served in process
//! (`service_common::dialable_data_planes`, which is a pipe to that plane's own handler and no
//! socket at all), so an answer here reaches the resource's own protocol handler and nothing
//! outside this process.

use ::service_common::vpc_resource_names::{InVpcNameAnswer, VpcResourceNameRegister};
use ::simple_dns::rdata::{RData, A};
use ::simple_dns::{Question, ResourceRecord, CLASS, QTYPE, TYPE};

use super::{Answered, ANSWER_TTL_SECONDS, RESPONSE_NAME_ERROR, RESPONSE_NO_ERROR};

/// What the registered services answer for the name `question` asks about inside the VPC
/// `vpc_id`, and `None` when no zone of theirs covers it — a question those zones do not answer
/// at all, which leaves it to the zones and the reading below them.
pub(super) fn answered_name(
    register: &VpcResourceNameRegister,
    vpc_id: &str,
    question: &Question<'_>,
) -> Option<Answered> {
    let addresses = match register.answer(vpc_id, &question.qname.to_string())? {
        // A name under a zone of the account's own that names no resource of it: the zone is
        // this resolver's authority, so the name does not exist.
        InVpcNameAnswer::Nonexistent => {
            return Some(Answered::of(Vec::new(), RESPONSE_NAME_ERROR, true))
        }
        InVpcNameAnswer::Addresses(addresses) => addresses,
    };
    if question.qtype != QTYPE::TYPE(TYPE::A) {
        // The name exists; this zone holds no record of the type asked about.
        return Some(Answered::of(Vec::new(), RESPONSE_NO_ERROR, true));
    }
    let records: Vec<ResourceRecord<'static>> = addresses
        .into_iter()
        .map(|address| {
            ResourceRecord::new(
                question.qname.clone().into_owned(),
                CLASS::IN,
                ANSWER_TTL_SECONDS,
                RData::A(A {
                    address: u32::from(address),
                }),
            )
        })
        .collect();
    Some(Answered::of(records, RESPONSE_NO_ERROR, true))
}
