// SPDX-License-Identifier: CC0-1.0

//! Retired: the rule this suite used to pin — that `CreateVpcConnection` answers a
//! `TargetClusterArn` this endpoint resolves no cluster for with the authorization
//! denial, and never as an absent resource — is not this service's.
//!
//! The recorded wire shows the service answering such a target as the absence it is:
//! HTTP 404 `NotFoundException`, naming the cluster member at fault, with the one
//! fixed not-found sentence this service reports every reference it holds no record
//! of with — the same answer its sibling that names its cluster in the BODY
//! (`GetCompatibleKafkaVersions`) gives, whatever the operation's published error
//! union lists. `crate::vpc_connection_target_resolution` pins that, over every way
//! a reference resolves to no cluster of this endpoint, and carries on the two
//! readings that are NOT an absence: a value that stands for no cluster resource at
//! all, which the authorization decision still answers, and an ARN of another
//! resource kind, which the operation refuses as the parameter it cannot read.
