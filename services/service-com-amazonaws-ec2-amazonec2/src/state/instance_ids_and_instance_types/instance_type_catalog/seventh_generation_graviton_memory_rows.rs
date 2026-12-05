// SPDX-License-Identifier: CC0-1.0

//! The published rows of the seventh generation AWS Graviton memory optimized family with NO
//! local instance store, read through [`super::published_instance_type_facts`] like every other
//! row of the catalog.
//!
//! The family is the hardware of its sibling with the `d`
//! ([`super::PUBLISHED_INSTANCE_TYPE_FACTS`]'s `r7gd` rows) without that host's local NVMe
//! devices, so it publishes that host's four EBS figures and its whole network ladder: one host,
//! one set of published figures. The recorded catalog reports the family as NOT the latest
//! generation of its line while still offering it on a Dedicated Host, so those two facts are
//! stated on every row.
//!
//! Its EBS figures are the Graviton3 memory ladder's rows of "Amazon EBS optimized instance
//! types": the sizes below the `8xlarge` publish a baseline they burst above, up to 10,000 Mbps
//! and 40,000 IOPS, and the bandwidth is dedicated from that size up, reaching the host's own
//! 20,000 Mbps and 80,000 IOPS on the two sizes that hold one. Its volumes come out of the pool
//! shared with its interfaces, which — the family carrying no local devices — leaves the limit
//! that pool's own arithmetic counts, so no row carries a figure for it.
//!
//! What the family's adapter publishes: ENA Express is offered at no size of it, and the number
//! of ENA queues cannot be changed. The smallest size takes two interfaces of four private
//! addresses each rather than the count its step of the size ladder publishes, and the Elastic
//! Fabric Adapter is offered on the two sizes that hold the whole host. That bare metal size
//! runs the caller's software on the host with no hypervisor under it, and publishes the HOST's
//! own features: CloudWatch action based recovery, and the trusted platform module its Nitro
//! card carries.

use super::*;

/// The published hardware facts of the seventh generation AWS Graviton memory optimized family's
/// instance types, one row per type.
pub(super) static SEVENTH_GENERATION_GRAVITON_MEMORY_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("r7g.medium")
        .previous_generation()
        .ebs(315, 2_500, 10_000, 40_000)
        .no_instance_store()
        .network("Up to 12.5 Gigabit")
        .interfaces(2)
        .ipv4_per_interface(4)
        .ena_srd(false)
        .flexible_ena_queues(false)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.large")
        .previous_generation()
        .ebs(630, 3_600, 10_000, 40_000)
        .no_instance_store()
        .network("Up to 12.5 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.xlarge")
        .previous_generation()
        .ebs(1_250, 6_000, 10_000, 40_000)
        .no_instance_store()
        .network("Up to 12.5 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.2xlarge")
        .previous_generation()
        .ebs(2_500, 12_000, 10_000, 40_000)
        .no_instance_store()
        .network("Up to 15 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.4xlarge")
        .previous_generation()
        .ebs(5_000, 20_000, 10_000, 40_000)
        .no_instance_store()
        .network("Up to 15 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.8xlarge")
        .previous_generation()
        .ebs(10_000, 40_000, 10_000, 40_000)
        .no_instance_store()
        .network("15 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.12xlarge")
        .previous_generation()
        .ebs(15_000, 60_000, 15_000, 60_000)
        .no_instance_store()
        .network("22.5 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.16xlarge")
        .previous_generation()
        .ebs(20_000, 80_000, 20_000, 80_000)
        .no_instance_store()
        .network("30 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .efa(1)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true),
    PublishedInstanceTypeFacts::of("r7g.metal")
        .previous_generation()
        .ebs(20_000, 80_000, 20_000, 80_000)
        .no_instance_store()
        .network("30 Gigabit")
        .ena_srd(false)
        .flexible_ena_queues(false)
        .efa(1)
        .processor("AWS", GRAVITON3_SUSTAINED_GHZ)
        .dedicated_hosts(true)
        .auto_recovery(true)
        .nitro_tpm(true),
];

/// The sustained all-core frequency, in GHz, of the AWS Graviton3 processor this generation's
/// families are built on, as the EC2 User Guide's "Instance types" chapter publishes it.
const GRAVITON3_SUSTAINED_GHZ: f64 = 2.6;
