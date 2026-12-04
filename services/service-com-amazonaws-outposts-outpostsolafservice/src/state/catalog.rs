// SPDX-License-Identifier: CC0-1.0

//! The two catalogs this service PUBLISHES — the orderable instance types and the
//! orderable hardware configurations — and the instance-type specifications both are
//! read off.
//!
//! All three are REFERENCE data rather than resources a caller creates — no operation
//! mutates any of them — so they live together, away from the store of created
//! resources: the configurations in the hardware catalog are described BY the
//! instance-type specifications (which instance types a configuration runs is those
//! specifications narrowed to the configuration's form factor and generation), and
//! what can be ORDERED is one entry per rack family of the same specifications, so a
//! single file is what keeps the three from drifting apart.

use sha2::{Digest, Sha256};

use crate::ops::types::{CatalogItem, DetailedInstanceTypeItem, EC2Capacity, FormFactorConfig};

use super::filter_accepts;

/// How many MiB of memory one GiB is, which turns a family's documented
/// GiB-per-vCPU ratio into the `MemoryInMib` the model reports.
const MIB_PER_GIB: i32 = 1024;

/// One EC2 instance FAMILY this service offers: the sizes it is offered in, the
/// hardware every size carries, and where an Outpost can be ordered with it.
///
/// A family is the unit because EC2 publishes a family's specifications as one rule
/// — every size in it carries the same memory per vCPU and the name is
/// `<family>.<size>` — so one row here expands to every size of that family and no
/// size can drift from its family's ratio. The row feeds BOTH reports this service
/// answers about instance types: its specifications
/// ([`instance_type_specifications`]), which is every size, and the catalog of what
/// can be ordered ([`orderable_instance_type_catalog`]), which is the family's whole
/// host alone.
struct OrderableFamily {
    /// The family prefix an instance type in it carries: `c5` in `c5.xlarge`.
    family: &'static str,
    /// GiB of memory per vCPU every size in this family carries.
    ///
    /// Source: the EC2 instance-type specifications AWS publishes — a
    /// compute-optimized family (`c5`, `c5d`, `c6gd`, `c6id`, `c7i`, `c8i`) carries
    /// 2 GiB per vCPU, a general-purpose one (`m5`, `m5d`, `m7i`, `m8i`) 4, and a
    /// memory- or storage-optimized one (`r5`, `r5d`, `r7i`, `r8i`, `i3en`) 8. A
    /// `d`-suffix family is its base family with local NVMe storage, so it carries
    /// the same vCPU and memory figures.
    memory_gib_per_vcpu: i32,
    /// Every size the family is offered in, as (size suffix, vCPUs, network
    /// performance).
    ///
    /// Source: the same EC2 instance-type specifications — `VCPUs` and
    /// `NetworkPerformance` are per-size figures, so each is spelled out per row
    /// rather than derived.
    sizes: &'static [(&'static str, i32, &'static str)],
    /// The `(FormFactor, OutpostGeneration)` pairs an Outpost carrying this family
    /// can be ordered as — the modelled `FormFactorConfig` list, which is a LIST
    /// because one instance type can be orderable in more than one of them.
    form_factors: &'static [(&'static str, &'static str)],
}

/// The EC2 instance families this service offers, each with every size it offers it
/// in.
///
/// Two different sources meet in each row. The hardware figures (the sizes, their
/// vCPU counts, the memory ratio and the network performance) are the EC2
/// instance-type specifications AWS publishes. WHICH generation and form factor a
/// family can be ordered in is the hardware AWS Outposts is built on: the
/// first-generation rack families are the compute-, general-purpose-, memory- and
/// storage-optimized families AWS Outposts racks have offered since launch, each in
/// its plain and (where it has one) its local-storage (`d`-suffix) form; the
/// second-generation rack families are the later Intel generations those racks are
/// built on, both the seventh (`c7i`, `m7i`, `r7i`) and the eighth (`c8i`, `m8i`,
/// `r8i`) in their compute-, general-purpose- and memory-optimized forms; and an
/// Outposts SERVER is built on the Graviton2 `c6gd` and the Intel `c6id`. A family is
/// published in EVERY (form factor, generation) it is offered in, which is why the
/// pairs are a list. The modelled value sets these name are
/// [`crate::ops::types::FORM_FACTOR_VALUES`] (`RACK` | `SERVER`) and
/// [`crate::ops::types::OUTPOST_GENERATION_VALUES`] (`GENERATION_1` |
/// `GENERATION_2`).
const ORDERABLE_FAMILIES: &[OrderableFamily] = &[
    OrderableFamily {
        family: "c5",
        memory_gib_per_vcpu: 2,
        sizes: &[
            ("large", 2, "Up to 10 Gigabit"),
            ("xlarge", 4, "Up to 10 Gigabit"),
            ("2xlarge", 8, "Up to 10 Gigabit"),
            ("4xlarge", 16, "Up to 10 Gigabit"),
            ("9xlarge", 36, "10 Gigabit"),
            ("12xlarge", 48, "12 Gigabit"),
            ("18xlarge", 72, "25 Gigabit"),
            ("24xlarge", 96, "25 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "m5",
        memory_gib_per_vcpu: 4,
        sizes: &[
            ("large", 2, "Up to 10 Gigabit"),
            ("xlarge", 4, "Up to 10 Gigabit"),
            ("2xlarge", 8, "Up to 10 Gigabit"),
            ("4xlarge", 16, "Up to 10 Gigabit"),
            ("8xlarge", 32, "10 Gigabit"),
            ("12xlarge", 48, "12 Gigabit"),
            ("16xlarge", 64, "20 Gigabit"),
            ("24xlarge", 96, "25 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "r5",
        memory_gib_per_vcpu: 8,
        sizes: &[
            ("large", 2, "Up to 10 Gigabit"),
            ("xlarge", 4, "Up to 10 Gigabit"),
            ("2xlarge", 8, "Up to 10 Gigabit"),
            ("4xlarge", 16, "Up to 10 Gigabit"),
            ("8xlarge", 32, "10 Gigabit"),
            ("12xlarge", 48, "12 Gigabit"),
            ("16xlarge", 64, "20 Gigabit"),
            ("24xlarge", 96, "25 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "c5d",
        memory_gib_per_vcpu: 2,
        sizes: &[
            ("large", 2, "Up to 10 Gigabit"),
            ("xlarge", 4, "Up to 10 Gigabit"),
            ("2xlarge", 8, "Up to 10 Gigabit"),
            ("4xlarge", 16, "Up to 10 Gigabit"),
            ("9xlarge", 36, "10 Gigabit"),
            ("12xlarge", 48, "12 Gigabit"),
            ("18xlarge", 72, "25 Gigabit"),
            ("24xlarge", 96, "25 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "m5d",
        memory_gib_per_vcpu: 4,
        sizes: &[
            ("large", 2, "Up to 10 Gigabit"),
            ("xlarge", 4, "Up to 10 Gigabit"),
            ("2xlarge", 8, "Up to 10 Gigabit"),
            ("4xlarge", 16, "Up to 10 Gigabit"),
            ("8xlarge", 32, "10 Gigabit"),
            ("12xlarge", 48, "12 Gigabit"),
            ("16xlarge", 64, "20 Gigabit"),
            ("24xlarge", 96, "25 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "r5d",
        memory_gib_per_vcpu: 8,
        sizes: &[
            ("large", 2, "Up to 10 Gigabit"),
            ("xlarge", 4, "Up to 10 Gigabit"),
            ("2xlarge", 8, "Up to 10 Gigabit"),
            ("4xlarge", 16, "Up to 10 Gigabit"),
            ("8xlarge", 32, "10 Gigabit"),
            ("12xlarge", 48, "12 Gigabit"),
            ("16xlarge", 64, "20 Gigabit"),
            ("24xlarge", 96, "25 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "i3en",
        memory_gib_per_vcpu: 8,
        sizes: &[
            ("large", 2, "Up to 25 Gigabit"),
            ("xlarge", 4, "Up to 25 Gigabit"),
            ("2xlarge", 8, "Up to 25 Gigabit"),
            ("3xlarge", 12, "Up to 25 Gigabit"),
            ("6xlarge", 24, "25 Gigabit"),
            ("12xlarge", 48, "50 Gigabit"),
            ("24xlarge", 96, "100 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "c6gd",
        memory_gib_per_vcpu: 2,
        sizes: &[
            ("medium", 1, "Up to 10 Gigabit"),
            ("large", 2, "Up to 10 Gigabit"),
            ("xlarge", 4, "Up to 10 Gigabit"),
            ("2xlarge", 8, "Up to 10 Gigabit"),
            ("4xlarge", 16, "Up to 10 Gigabit"),
            ("8xlarge", 32, "12 Gigabit"),
            ("12xlarge", 48, "20 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_SERVER, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "c6id",
        memory_gib_per_vcpu: 2,
        sizes: &[
            ("large", 2, "Up to 12.5 Gigabit"),
            ("xlarge", 4, "Up to 12.5 Gigabit"),
            ("2xlarge", 8, "Up to 12.5 Gigabit"),
            ("4xlarge", 16, "Up to 12.5 Gigabit"),
            ("8xlarge", 32, "12.5 Gigabit"),
            ("12xlarge", 48, "18.75 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
            ("24xlarge", 96, "37.5 Gigabit"),
            ("32xlarge", 128, "50 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_SERVER, OUTPOST_GENERATION_1)],
    },
    OrderableFamily {
        family: "c7i",
        memory_gib_per_vcpu: 2,
        sizes: &[
            ("large", 2, "Up to 12.5 Gigabit"),
            ("xlarge", 4, "Up to 12.5 Gigabit"),
            ("2xlarge", 8, "Up to 12.5 Gigabit"),
            ("4xlarge", 16, "Up to 12.5 Gigabit"),
            ("8xlarge", 32, "12.5 Gigabit"),
            ("12xlarge", 48, "18.75 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
            ("24xlarge", 96, "37.5 Gigabit"),
            ("48xlarge", 192, "50 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_2)],
    },
    OrderableFamily {
        family: "m7i",
        memory_gib_per_vcpu: 4,
        sizes: &[
            ("large", 2, "Up to 12.5 Gigabit"),
            ("xlarge", 4, "Up to 12.5 Gigabit"),
            ("2xlarge", 8, "Up to 12.5 Gigabit"),
            ("4xlarge", 16, "Up to 12.5 Gigabit"),
            ("8xlarge", 32, "12.5 Gigabit"),
            ("12xlarge", 48, "18.75 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
            ("24xlarge", 96, "37.5 Gigabit"),
            ("48xlarge", 192, "50 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_2)],
    },
    OrderableFamily {
        family: "r7i",
        memory_gib_per_vcpu: 8,
        sizes: &[
            ("large", 2, "Up to 12.5 Gigabit"),
            ("xlarge", 4, "Up to 12.5 Gigabit"),
            ("2xlarge", 8, "Up to 12.5 Gigabit"),
            ("4xlarge", 16, "Up to 12.5 Gigabit"),
            ("8xlarge", 32, "12.5 Gigabit"),
            ("12xlarge", 48, "18.75 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
            ("24xlarge", 96, "37.5 Gigabit"),
            ("48xlarge", 192, "50 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_2)],
    },
    OrderableFamily {
        family: "c8i",
        memory_gib_per_vcpu: 2,
        sizes: &[
            ("large", 2, "Up to 12.5 Gigabit"),
            ("xlarge", 4, "Up to 12.5 Gigabit"),
            ("2xlarge", 8, "Up to 12.5 Gigabit"),
            ("4xlarge", 16, "Up to 12.5 Gigabit"),
            ("8xlarge", 32, "12.5 Gigabit"),
            ("12xlarge", 48, "18.75 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
            ("24xlarge", 96, "37.5 Gigabit"),
            ("32xlarge", 128, "50 Gigabit"),
            ("48xlarge", 192, "75 Gigabit"),
            ("96xlarge", 384, "100 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_2)],
    },
    OrderableFamily {
        family: "m8i",
        memory_gib_per_vcpu: 4,
        sizes: &[
            ("large", 2, "Up to 12.5 Gigabit"),
            ("xlarge", 4, "Up to 12.5 Gigabit"),
            ("2xlarge", 8, "Up to 12.5 Gigabit"),
            ("4xlarge", 16, "Up to 12.5 Gigabit"),
            ("8xlarge", 32, "12.5 Gigabit"),
            ("12xlarge", 48, "18.75 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
            ("24xlarge", 96, "37.5 Gigabit"),
            ("32xlarge", 128, "50 Gigabit"),
            ("48xlarge", 192, "75 Gigabit"),
            ("96xlarge", 384, "100 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_2)],
    },
    OrderableFamily {
        family: "r8i",
        memory_gib_per_vcpu: 8,
        sizes: &[
            ("large", 2, "Up to 12.5 Gigabit"),
            ("xlarge", 4, "Up to 12.5 Gigabit"),
            ("2xlarge", 8, "Up to 12.5 Gigabit"),
            ("4xlarge", 16, "Up to 12.5 Gigabit"),
            ("8xlarge", 32, "12.5 Gigabit"),
            ("12xlarge", 48, "18.75 Gigabit"),
            ("16xlarge", 64, "25 Gigabit"),
            ("24xlarge", 96, "37.5 Gigabit"),
            ("32xlarge", 128, "50 Gigabit"),
            ("48xlarge", 192, "75 Gigabit"),
            ("96xlarge", 384, "100 Gigabit"),
        ],
        form_factors: &[(FORM_FACTOR_RACK, OUTPOST_GENERATION_2)],
    },
];

/// The `FormFactor` an Outposts RACK carries, from the modelled value set
/// [`crate::ops::types::FORM_FACTOR_VALUES`].
pub const FORM_FACTOR_RACK: &str = "RACK";

/// The `FormFactor` an Outposts SERVER carries. See [`FORM_FACTOR_RACK`].
pub const FORM_FACTOR_SERVER: &str = "SERVER";

/// The first-generation `OutpostGeneration`, from the modelled value set
/// [`crate::ops::types::OUTPOST_GENERATION_VALUES`] — "`GENERATION_1` for
/// first-generation rack deployments", as
/// `ListOrderableInstanceTypes$OutpostGenerationFilter` documents it.
pub const OUTPOST_GENERATION_1: &str = "GENERATION_1";

/// The second-generation `OutpostGeneration`. See [`OUTPOST_GENERATION_1`].
pub const OUTPOST_GENERATION_2: &str = "GENERATION_2";

/// One catalog entry: the modelled [`DetailedInstanceTypeItem`] plus its position in
/// the catalog's stable order.
///
/// The catalog is REFERENCE data, not a resource a caller creates, so the sequence is
/// the entry's position in that order rather than a creation counter — it is what
/// [`super::page`] cuts pages at and what a `NextToken` names, exactly as a created
/// resource's [`super::SiteRecord::sequence`] is.
#[derive(Debug, Clone)]
pub struct OrderableInstanceTypeRecord {
    /// Position in the catalog's stable order. See [`super::SiteRecord::sequence`].
    pub sequence: u64,
    /// The entry as `ListOrderableInstanceTypes` reports it.
    pub instance_type: DetailedInstanceTypeItem,
}

impl OrderableInstanceTypeRecord {
    /// Whether an Outpost of `generation` can be ordered with this instance type:
    /// whether ANY of its `FormFactorConfigs` names that generation.
    ///
    /// `FormFactorConfigs` is a list of the (form factor, generation) combinations
    /// the instance type is offered in, so one entry naming the generation is what
    /// makes the entry orderable in it — the same "matches any of the values" rule
    /// every filter in this API follows.
    pub fn is_orderable_in(&self, generation: &str) -> bool {
        self.instance_type
            .form_factor_configs
            .iter()
            .flatten()
            .any(|config| config.outpost_generation.as_deref() == Some(generation))
    }

    /// Whether this instance type is offered on `form_factor` hardware of
    /// `generation`: whether ANY of its `FormFactorConfigs` names that PAIR.
    ///
    /// The narrower question [`Self::is_orderable_in`] asks of the generation alone,
    /// asked of one whole configuration — which is what tells which instance types a
    /// given piece of hardware runs (see [`catalog_item_catalog`]).
    pub fn is_offered_as(&self, form_factor: &str, generation: &str) -> bool {
        self.instance_type
            .form_factor_configs
            .iter()
            .flatten()
            .any(|config| {
                config.form_factor.as_deref() == Some(form_factor)
                    && config.outpost_generation.as_deref() == Some(generation)
            })
    }
}

/// One SIZE of one family as the modelled [`DetailedInstanceTypeItem`] reports it.
///
/// Projecting a size here is what keeps every entry consistent with its family's
/// published ratio: `MemoryInMib` is the size's vCPU count times the family's GiB per
/// vCPU times [`MIB_PER_GIB`], never a per-size figure that could disagree with it.
fn instance_type_item(
    family: &OrderableFamily,
    size: &str,
    vcpus: i32,
    network_performance: &str,
) -> DetailedInstanceTypeItem {
    DetailedInstanceTypeItem {
        instance_type: Some(format!("{}.{size}", family.family)),
        vcp_us: Some(vcpus),
        memory_in_mib: vcpus * family.memory_gib_per_vcpu * MIB_PER_GIB,
        network_performance: Some(network_performance.to_string()),
        form_factor_configs: Some(
            family
                .form_factors
                .iter()
                .map(|(form_factor, generation)| FormFactorConfig {
                    form_factor: Some((*form_factor).to_string()),
                    outpost_generation: Some((*generation).to_string()),
                })
                .collect(),
        ),
    }
}

/// `items` as the records a read of a catalog pages through: in one order, each
/// numbered by its position in it.
///
/// The order is by instance type name so it is stable across processes — a page token
/// names a position in it, so the order a caller pages through must not depend on how
/// the table above happens to be written.
fn sequenced(mut items: Vec<DetailedInstanceTypeItem>) -> Vec<OrderableInstanceTypeRecord> {
    items.sort_by(|left, right| left.instance_type.cmp(&right.instance_type));
    items
        .into_iter()
        .enumerate()
        .map(|(index, instance_type)| OrderableInstanceTypeRecord {
            sequence: u64::try_from(index).unwrap_or_default() + 1,
            instance_type,
        })
        .collect()
}

/// The WHOLE HOST of a family: the largest size it is offered in, as (size suffix,
/// vCPUs, network performance), or `None` for a family offered in no size at all.
///
/// One instance of that size IS one physical host of the family — every smaller size
/// is a slice of the same host — which is why it is the size an Outpost's EC2
/// capacity is ordered in (see [`orderable_instance_type_catalog`]) and the size the
/// published capacity of a configuration names (`EC2Capacity$MaxSize`, "the maximum
/// size of the EC2 capacity", counted in `Quantity` whole hosts).
fn whole_host(family: &OrderableFamily) -> Option<&(&'static str, i32, &'static str)> {
    family.sizes.iter().max_by_key(|(_, vcpus, _)| *vcpus)
}

/// Every instance type this service knows the hardware specifications of: every size
/// of every family in [`ORDERABLE_FAMILIES`].
///
/// This is the specification table, not the published catalog: a caller configures an
/// Outpost's capacity in any size of a family its hardware runs — a capacity task
/// names an instance type, and what one Outpost SUPPORTS is every size that fits its
/// hardware — so the vCPU count of each size has to be a figure this service holds.
/// What can be ORDERED is the narrower list [`orderable_instance_type_catalog`]
/// publishes.
pub fn instance_type_specifications() -> Vec<OrderableInstanceTypeRecord> {
    // The table may only ever name values the model declares, so it is checked
    // against the GENERATED value sets rather than trusted to agree with them: a
    // model that renames a `FormFactor` or an `OutpostGeneration` trips this in every
    // debug build instead of letting a catalog report an unmodelled member.
    debug_assert!(
        ORDERABLE_FAMILIES
            .iter()
            .flat_map(|family| family.form_factors)
            .all(|(form_factor, generation)| {
                crate::ops::types::FORM_FACTOR_VALUES.contains(form_factor)
                    && crate::ops::types::OUTPOST_GENERATION_VALUES.contains(generation)
            }),
        "every catalog configuration names a modelled FormFactor and OutpostGeneration"
    );
    sequenced(
        ORDERABLE_FAMILIES
            .iter()
            .flat_map(|family| {
                family
                    .sizes
                    .iter()
                    .map(move |(size, vcpus, network_performance)| {
                        instance_type_item(family, size, *vcpus, network_performance)
                    })
            })
            .collect(),
    )
}

/// The orderable-instance-type catalog this service publishes: one entry per RACK
/// family it offers, naming that family's WHOLE HOST ([`whole_host`]).
///
/// EC2 capacity is ordered for an Outpost in whole hosts — a line item of an order
/// adds hosts of a family to the hardware, and the capacity a configuration carries
/// is published as `EC2Capacity$MaxSize` with a `Quantity` of them — so the instance
/// types that can be ordered are the host types, one per family, and the smaller
/// sizes of a family are configured on a host already installed rather than ordered.
/// Those smaller sizes are therefore specifications this service holds
/// ([`instance_type_specifications`]) rather than entries it publishes as orderable.
///
/// What capacity is ordered BY the instance type is rack capacity, which is the
/// question this read answers: its own `OutpostGenerationFilter` selects "the
/// generation of hardware", documented per value as a generation of "rack
/// deployments" ([`OUTPOST_GENERATION_1`]). An Outposts SERVER is one host of its own
/// — it is ordered as a whole unit from the hardware catalog
/// ([`catalog_item_catalog`]), carrying the instance type its hardware comes with —
/// so a SERVER-only family is hardware this service holds specifications for and
/// publishes capacity of ([`ec2_capacities`]) without publishing it as a type
/// capacity can be ordered in.
pub fn orderable_instance_type_catalog() -> Vec<OrderableInstanceTypeRecord> {
    sequenced(
        ORDERABLE_FAMILIES
            .iter()
            .filter(|family| {
                family
                    .form_factors
                    .iter()
                    .any(|(form_factor, _)| *form_factor == FORM_FACTOR_RACK)
            })
            .filter_map(|family| {
                whole_host(family).map(|(size, vcpus, network_performance)| {
                    instance_type_item(family, size, *vcpus, network_performance)
                })
            })
            .collect(),
    )
}

/// The `CatalogItemClass` an Outposts RACK configuration is published as, from the
/// modelled value set [`crate::ops::types::CATALOG_ITEM_CLASS_VALUES`] (`RACK` |
/// `SERVER`).
///
/// A class names the same kind of hardware the modelled `FormFactor` does
/// ([`FORM_FACTOR_RACK`]), which is what lets a configuration's class select the
/// instance types an Outpost of that hardware runs (see [`catalog_item_catalog`]).
pub const CATALOG_ITEM_CLASS_RACK: &str = "RACK";

/// The `CatalogItemClass` an Outposts SERVER configuration is published as. See
/// [`CATALOG_ITEM_CLASS_RACK`].
pub const CATALOG_ITEM_CLASS_SERVER: &str = "SERVER";

/// The `CatalogItemStatus` a configuration that can still be ordered carries, from
/// the modelled value set [`crate::ops::types::CATALOG_ITEM_STATUS_VALUES`]
/// (`AVAILABLE` | `DISCONTINUED`).
pub const CATALOG_ITEM_STATUS_AVAILABLE: &str = "AVAILABLE";

/// The `CatalogItemStatus` a configuration that is no longer offered carries.
///
/// A discontinued item stays IN the catalog — it is still what an Outpost already
/// installed was ordered as — so a read of the catalog reports it; the operation
/// models no status filter to leave it out with. See
/// [`CATALOG_ITEM_STATUS_AVAILABLE`].
pub const CATALOG_ITEM_STATUS_DISCONTINUED: &str = "DISCONTINUED";

/// The `CurrentType` a configuration whose hardware takes alternating current is
/// published with.
///
/// `CurrentType` is one of the five rack descriptors the published model snapshot
/// declares no member for and a read of the catalog nevertheless reports (see
/// `smithy-model/LOCAL-ADDITIONS.md`), so neither the value set nor a default is
/// modelled: the member is a fact OF the hardware, carried per configuration in
/// [`CatalogConfiguration::current_type`], and every configuration this service
/// publishes is AC-powered hardware.
pub const CURRENT_TYPE_AC: &str = "AC";

/// The `Dimensions` an Outposts RACK configuration is published in: the rack the
/// hardware is installed as, which is the whole unit such a configuration is ordered
/// in. See [`CURRENT_TYPE_AC`] for why the value set is this crate's own.
pub const DIMENSIONS_OUTPOST_RACK: &str = "OUTPOST_RACK";

/// The `Dimensions` of the 1U Outposts SERVER configuration.
///
/// AWS offers an Outposts server in a 1U and a 2U form factor, so a server
/// configuration is published in the one its own hardware is built in rather than in
/// the rack enclosure a rack configuration carries. See [`CURRENT_TYPE_AC`].
pub const DIMENSIONS_OUTPOST_SERVER_1U: &str = "OUTPOST_SERVER_1U";

/// The `Dimensions` of the 2U Outposts SERVER configuration. See
/// [`DIMENSIONS_OUTPOST_SERVER_1U`].
pub const DIMENSIONS_OUTPOST_SERVER_2U: &str = "OUTPOST_SERVER_2U";

/// How many rack units an Outposts RACK configuration is: the 42U rack AWS installs
/// at a site, which is the height its `RackUnitHeight` reports.
const RACK_UNITS_RACK: i32 = 42;

/// How many rack units the 1U Outposts SERVER configuration is. See
/// [`DIMENSIONS_OUTPOST_SERVER_1U`].
const RACK_UNITS_SERVER_1U: i32 = 1;

/// How many rack units the 2U Outposts SERVER configuration is. See
/// [`DIMENSIONS_OUTPOST_SERVER_2U`].
const RACK_UNITS_SERVER_2U: i32 = 2;

/// The `RackUnitHeight` of hardware `units` rack units high, in the form this API
/// spells such a height (`HEIGHT_42U` for the 42U rack).
///
/// Stated once, so the height a configuration reports is always the height the
/// configuration itself records ([`CatalogConfiguration::rack_units`]) rather than a
/// code written out per row. See [`CURRENT_TYPE_AC`].
fn rack_unit_height(units: i32) -> String {
    format!("HEIGHT_{units}U")
}

/// The Amazon EBS storage option, from the modelled `SupportedStorageEnum` value set
/// [`crate::ops::types::SUPPORTED_STORAGE_ENUM_VALUES`] (`EBS` | `S3`).
pub const SUPPORTED_STORAGE_EBS: &str = "EBS";

/// The Amazon S3 storage option. See [`SUPPORTED_STORAGE_EBS`].
pub const SUPPORTED_STORAGE_S3: &str = "S3";

/// The bytes one terabyte of published S3 on Outposts capacity holds.
///
/// AWS publishes the S3 on Outposts capacity options of a rack in decimal
/// terabytes, so that is the unit [`CatalogConfiguration::s3_capacity_bytes`]
/// converts from.
const PUBLISHED_TERABYTE: i64 = 1_000_000_000_000;

/// The `RackScalingType` of a configuration that scales as one rack, from the
/// modelled value set [`crate::ops::types::RACK_SCALING_TYPE_VALUES`]
/// (`SINGLE_RACK` | `MULTI_RACK`), which `CatalogItem$RackScalingType` documents as
/// its valid values.
pub const RACK_SCALING_TYPE_SINGLE_RACK: &str = "SINGLE_RACK";

/// The `RackScalingType` of a configuration that scales across racks. See
/// [`RACK_SCALING_TYPE_SINGLE_RACK`].
pub const RACK_SCALING_TYPE_MULTI_RACK: &str = "MULTI_RACK";

/// The literal prefix every `SkuCode` carries, as the modelled pattern
/// `^OR-[A-Z0-9]{7}$` spells it.
const SKU_PREFIX: &str = "OR-";

/// How many characters of [`SKU_ALPHABET`] follow that prefix, from the same pattern.
const SKU_BODY: usize = 7;

/// The alphabet a `SkuCode`'s body is drawn from, from the same pattern's
/// `[A-Z0-9]`.
const SKU_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// The `SkuCode` a hardware configuration is published under, derived from `seed`:
/// the configuration's own facts.
///
/// A SKU is not a resource a caller creates, so it is DERIVED rather than minted —
/// the same configuration is published under the same code in every process, which
/// is what lets a caller that read a SKU out of the catalog read that item back by
/// it later. The rendering is exactly the modelled `SkuCode` pattern.
fn sku_code(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let body: String = digest
        .iter()
        .take(SKU_BODY)
        .map(|byte| char::from(SKU_ALPHABET[usize::from(*byte) % SKU_ALPHABET.len()]))
        .collect();
    format!("{SKU_PREFIX}{body}")
}

/// How many instance families one published hardware configuration carries capacity
/// of at most.
///
/// A configuration is ONE piece of hardware built out of whole hosts, so it carries a
/// specific, small number of hosts of one family or of two — not one host of every
/// family its generation runs. The ceiling is stated once so a row cannot quietly
/// grow into a projection of the instance-type catalog again (see
/// [`CatalogConfiguration::capacities`]).
const MAX_PUBLISHED_FAMILIES: usize = 2;

/// One hardware configuration in the catalog this service publishes: what it is,
/// what it draws and weighs, how it attaches to the Region, which storage it
/// supports and how much EC2 capacity it carries.
struct CatalogConfiguration {
    /// The `CatalogItemClass` the configuration is published as.
    item_class: &'static str,
    /// The `OutpostGeneration` of its hardware, which together with `item_class`
    /// selects the instance types it runs. Not reported: the modelled `CatalogItem`
    /// carries no generation, only what it implies.
    generation: &'static str,
    /// The `CatalogItemStatus` the configuration is published in.
    item_status: &'static str,
    /// `CurrentType`: the power current its hardware takes
    /// ([`CURRENT_TYPE_AC`]).
    current_type: &'static str,
    /// `Dimensions`: the form factor its hardware is built in
    /// ([`DIMENSIONS_OUTPOST_RACK`]).
    dimensions: &'static str,
    /// How many rack units high its hardware is, which is what `RackUnitHeight`
    /// reports ([`rack_unit_height`]).
    rack_units: i32,
    /// `PowerKva`: the power the configuration draws.
    power_kva: f32,
    /// `WeightLbs`: what the configuration weighs.
    weight_lbs: i32,
    /// `SupportedUplinkGbps`: the uplink speeds it supports for the connection to
    /// the Region, which is also what its `SupportedUplinkGiB` reports.
    supported_uplink_gbps: &'static [i32],
    /// `SupportedStorage`: the storage options it supports.
    supported_storage: &'static [&'static str],
    /// How much Amazon S3 storage capacity, in bytes, this configuration carries —
    /// zero for one that supports no S3 storage, which therefore has no S3 capacity
    /// to provision on an Outpost ordered from it.
    ///
    /// Held beside `supported_storage` because that member says WHICH storage
    /// options the hardware supports and never how much of each: the figure is the
    /// one an S3 on Outposts bucket's capacity is drawn from, which no member of this
    /// API reports. The values are AWS's published S3 on Outposts capacity options
    /// (26, 48, 96, 240 and 380 TB), the one an S3-capable configuration is offered
    /// with growing with the EC2 capacity it carries — this emulator's own catalog
    /// assignment, exactly as which configurations are offered at all is.
    s3_capacity_bytes: i64,
    /// `RackScalingType`, or `None` for a configuration rack scaling does not apply
    /// to — a single server is not a rack, so it scales as neither one rack nor
    /// several, and the member is omitted rather than given a value the hardware has
    /// no answer for.
    rack_scaling_type: Option<&'static str>,
    /// The EC2 capacity this configuration is built out of, as `(family, whole
    /// hosts)` pairs.
    ///
    /// This is the capacity OF one piece of hardware, which is what `EC2Capacities`
    /// reports ("Information about the EC2 capacity of an item", counted in
    /// `Quantity`): a configuration carries a specific, small number of whole hosts
    /// ([`whole_host`]) of one or two instance families — never one of every family
    /// the generation runs — so the quantity of each is published HERE, per
    /// configuration, rather than computed from a total.
    ///
    /// Only the family is written out: the size each published capacity names is that
    /// family's whole host on this configuration's own hardware ([`published_host`]),
    /// so a row can never name a size the service does not offer that family in, and
    /// how much compute the configuration carries altogether is the sum of those
    /// hosts ([`configuration_capacity_vcpus`]).
    capacities: &'static [(&'static str, i32)],
}

impl CatalogConfiguration {
    /// The seed [`sku_code`] derives this configuration's `CatalogItemId` from:
    /// every fact that distinguishes it from another row, so two different
    /// configurations are never published under one SKU.
    fn sku_seed(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{:?}|{:?}|{:?}|{}",
            self.item_class,
            self.generation,
            self.item_status,
            self.power_kva,
            self.weight_lbs,
            self.capacities,
            self.supported_uplink_gbps,
            self.supported_storage,
            self.rack_scaling_type.unwrap_or_default(),
        )
    }
}

/// The catalog of orderable hardware configurations this service publishes: one row
/// per configuration AWS offers, each a single piece of hardware carrying its own
/// published facts.
///
/// Every figure on a row is a fact OF that one configuration: the power it draws,
/// what it weighs, the uplink speeds it supports, its storage options, the status it
/// is offered in and the EC2 capacity it is built out of — a specific, small number
/// of whole hosts of one or two instance families
/// ([`CatalogConfiguration::capacities`]). None of them is a projection of another
/// table: a configuration is not built with one host of every family its generation
/// runs, and its power and weight are its hardware's own figures rather than values
/// taken from the modelled `PowerDrawKva` / `MaximumSupportedWeightLbs` sets, which
/// are what a SITE declares it can provide and support at a rack position rather
/// than what a piece of hardware draws and weighs.
///
/// WHICH configurations are offered, and each one's published figures, are
/// service-owned reference data: the model declares the catalog's contents nowhere
/// and AWS prices a configuration per quote rather than publishing a
/// machine-readable catalog, so these rows are this service's own published catalog,
/// exactly as [`ORDERABLE_FAMILIES`]'s generation assignment is. The uplink speeds
/// stay inside the modelled `UplinkGbps` set (`UPLINK_1G` | `UPLINK_10G` |
/// `UPLINK_40G` | `UPLINK_100G`), read as the Gbps figures `SupportedUplinkGbps`
/// reports, because that member's own value set IS modelled. A server is not a rack,
/// so its power and weight are the hardware's own rather than a rack position's, so
/// are its form factor and height ([`DIMENSIONS_OUTPOST_SERVER_1U`]), and rack
/// scaling does not apply to it.
const CATALOG_ITEMS: &[CatalogConfiguration] = &[
    // Rack configurations built on first-generation hardware: the compute-,
    // general-purpose-, memory- and storage-optimized families those racks are
    // offered with, each configuration carrying its own number of whole hosts.
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 6.39,
        weight_lbs: 1328,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 26 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("c5", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 10.1,
        weight_lbs: 1392,
        supported_uplink_gbps: &[1, 10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("c5", 4)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 7.6,
        weight_lbs: 1346,
        supported_uplink_gbps: &[10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 48 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("c5d", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 12.5,
        weight_lbs: 1424,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("c5d", 6)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 7.72,
        weight_lbs: 1352,
        supported_uplink_gbps: &[1, 10],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("m5", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 11.2,
        weight_lbs: 1408,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 96 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("m5", 5)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 6.45,
        weight_lbs: 1330,
        supported_uplink_gbps: &[10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("m5d", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 10.4,
        weight_lbs: 1396,
        supported_uplink_gbps: &[10, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 48 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("m5d", 4)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 7.84,
        weight_lbs: 1354,
        supported_uplink_gbps: &[1, 10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("r5", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 12.9,
        weight_lbs: 1430,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 240 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("r5", 6)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 9.1,
        weight_lbs: 1372,
        supported_uplink_gbps: &[10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("r5d", 3)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_DISCONTINUED,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 15.6,
        weight_lbs: 1468,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 380 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("r5d", 8)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 8.1,
        weight_lbs: 1360,
        supported_uplink_gbps: &[10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 26 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("i3en", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 11.5,
        weight_lbs: 1412,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 96 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("i3en", 4)],
    },
    // Rack configurations whose hardware mixes two families: one piece of hardware
    // carrying its own quantity of each.
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 10.8,
        weight_lbs: 1400,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 48 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("c5", 2), ("m5", 3)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 9.6,
        weight_lbs: 1380,
        supported_uplink_gbps: &[10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("m5", 2), ("r5", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_DISCONTINUED,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 8.6,
        weight_lbs: 1364,
        supported_uplink_gbps: &[1, 10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("c5d", 1), ("i3en", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 9.9,
        weight_lbs: 1386,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 26 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("m5d", 3), ("r5d", 1)],
    },
    // Rack configurations built on second-generation hardware: the later Intel
    // generations those racks are offered with.
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 6.75,
        weight_lbs: 1336,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 26 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("c7i", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 10.2,
        weight_lbs: 1390,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("c7i", 3)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 8.4,
        weight_lbs: 1358,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 48 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("m7i", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 11.9,
        weight_lbs: 1418,
        supported_uplink_gbps: &[10, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("m7i", 4)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 6.9,
        weight_lbs: 1340,
        supported_uplink_gbps: &[10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("r7i", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 13.1,
        weight_lbs: 1428,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 240 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("r7i", 5)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 7.2,
        weight_lbs: 1344,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 26 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("c8i", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 9.4,
        weight_lbs: 1376,
        supported_uplink_gbps: &[40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("c8i", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 7.35,
        weight_lbs: 1348,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("m8i", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 11.1,
        weight_lbs: 1404,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 96 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("m8i", 3)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 7.5,
        weight_lbs: 1350,
        supported_uplink_gbps: &[10, 40],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 26 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("r8i", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 9.8,
        weight_lbs: 1384,
        supported_uplink_gbps: &[40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("r8i", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 13.3,
        weight_lbs: 1432,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 380 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("m7i", 2), ("r7i", 5)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 10.6,
        weight_lbs: 1398,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_SINGLE_RACK),
        capacities: &[("c7i", 2), ("m7i", 2)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 10.9,
        weight_lbs: 1402,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 48 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("c7i", 1), ("r7i", 3)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 11.4,
        weight_lbs: 1410,
        supported_uplink_gbps: &[40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS, SUPPORTED_STORAGE_S3],
        s3_capacity_bytes: 96 * PUBLISHED_TERABYTE,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("c8i", 2), ("m8i", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_RACK,
        generation: OUTPOST_GENERATION_2,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_RACK,
        rack_units: RACK_UNITS_RACK,
        power_kva: 12.2,
        weight_lbs: 1420,
        supported_uplink_gbps: &[10, 40, 100],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: Some(RACK_SCALING_TYPE_MULTI_RACK),
        capacities: &[("m8i", 1), ("r8i", 2)],
    },
    // Server configurations: one host of the hardware the server itself is built on,
    // in the form factor that hardware is built in.
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_SERVER,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_SERVER_1U,
        rack_units: RACK_UNITS_SERVER_1U,
        power_kva: 0.5,
        weight_lbs: 50,
        supported_uplink_gbps: &[1, 10],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: None,
        capacities: &[("c6gd", 1)],
    },
    CatalogConfiguration {
        item_class: CATALOG_ITEM_CLASS_SERVER,
        generation: OUTPOST_GENERATION_1,
        item_status: CATALOG_ITEM_STATUS_AVAILABLE,
        current_type: CURRENT_TYPE_AC,
        dimensions: DIMENSIONS_OUTPOST_SERVER_2U,
        rack_units: RACK_UNITS_SERVER_2U,
        power_kva: 1.0,
        weight_lbs: 70,
        supported_uplink_gbps: &[1, 10],
        supported_storage: &[SUPPORTED_STORAGE_EBS],
        s3_capacity_bytes: 0,
        rack_scaling_type: None,
        capacities: &[("c6id", 1)],
    },
];

/// One entry of the catalog of items: the modelled [`CatalogItem`] as a read of the
/// catalog reports it, plus the entry's position in the catalog's stable order and
/// the facts of the configuration the projection does not carry.
///
/// The catalog is REFERENCE data, not a resource a caller creates, so the sequence is
/// the entry's position in that order rather than a creation counter — exactly as
/// [`OrderableInstanceTypeRecord::sequence`] is.
#[derive(Debug, Clone)]
pub struct CatalogItemRecord {
    /// Position in the catalog's stable order. See [`super::SiteRecord::sequence`].
    pub sequence: u64,
    /// How many vCPUs of EC2 capacity this item's hardware carries.
    ///
    /// Held BESIDE the projection because the modelled `CatalogItem` reports the
    /// capacity per instance family rather than one total ([`ec2_capacities`]): it is
    /// the sum of the whole hosts the item publishes
    /// ([`configuration_capacity_vcpus`]), which is the published size of the
    /// hardware and what a subscription on it is priced by (see
    /// [`super::ComAmazonawsOutpostsOutpostsolafserviceState::renewal_pricing`]).
    pub capacity_vcpus: i32,
    /// How much Amazon S3 storage capacity, in bytes, this item's hardware carries.
    ///
    /// Held BESIDE the projection for the reason [`Self::capacity_vcpus`] is: the
    /// modelled `CatalogItem` reports WHICH storage options an item supports and
    /// never how much of each. It is the published S3 capacity of the hardware,
    /// which is what an Outpost ordered from this item has provisioned on it (see
    /// [`CatalogConfiguration::s3_capacity_bytes`]).
    pub s3_capacity_bytes: i64,
    /// The `OutpostGeneration` of this item's hardware.
    ///
    /// Held BESIDE the projection for the reason [`Self::capacity_vcpus`] is: the
    /// modelled `CatalogItem` carries no generation of a configuration, only what it
    /// implies. It is the generation of the hardware an
    /// Outpost ordered from this item is installed with, which is the generation that
    /// Outpost then reports as its own (see
    /// [`super::ComAmazonawsOutpostsOutpostsolafserviceState::installed_configuration`]).
    pub generation: &'static str,
    /// The `CatalogItemClass` this item is published as.
    ///
    /// Held beside the projection — which reports the class as well — because it is
    /// the configuration's OWN fact: the one `ListCatalogItems$ItemClassFilter`
    /// selects on ([`Self::is_class`]), and the class whose hardware an Outpost of the
    /// same form factor is installed with (see
    /// [`super::ComAmazonawsOutpostsOutpostsolafserviceState::installed_configuration`]).
    /// A filtered read therefore never selects on a class different from the one the
    /// item reports.
    pub class: &'static str,
    /// The entry as a read of the catalog reports it.
    pub item: CatalogItem,
}

impl CatalogItemRecord {
    /// Whether an order can still be placed for the configuration this item
    /// publishes: whether its published `CatalogItemStatus` is the one a
    /// configuration that can still be ordered carries
    /// ([`CATALOG_ITEM_STATUS_AVAILABLE`]).
    ///
    /// The question is asked of the status the catalog publishes NOW, so the one
    /// operation that orders a published configuration reads it there rather than
    /// keeping a second list of which SKUs are orderable. Anything other than that
    /// status — [`CATALOG_ITEM_STATUS_DISCONTINUED`], or a status this service does
    /// not publish an item in at all — is not a configuration still being offered.
    pub fn is_orderable(&self) -> bool {
        self.item.item_status.as_deref() == Some(CATALOG_ITEM_STATUS_AVAILABLE)
    }

    /// Whether this item is of ANY of the classes a filter names.
    ///
    /// Asked of the class the catalog publishes this item as ([`Self::class`]), the
    /// same fact every other reader of an item's class reads, so a filtered read can
    /// never select on a class different from the one the item is published as. The
    /// class is a SINGLE-valued fact about an item, so the selection is the one rule
    /// every list of this service applies to a `*Filter` member — a filter is a list
    /// of accepted values, and one carrying no value at all narrows nothing, exactly
    /// as an absent one does. That rule lives in [`filter_accepts`] and is stated
    /// only there; this method only says which fact the filter selects on.
    pub fn is_class(&self, classes: &[String]) -> bool {
        filter_accepts(Some(classes), Some(self.class))
    }

    /// Whether this item supports ANY of the storage options a filter names.
    ///
    /// The storage options are a MULTI-valued fact about an item — the item matches
    /// when any of its own values is one of the accepted ones — which is not the
    /// single-valued selection [`filter_accepts`] covers, so the quantifier over the
    /// record's own values is spelled out here.
    pub fn supports_storage(&self, options: &[String]) -> bool {
        options.is_empty()
            || self
                .item
                .supported_storage
                .iter()
                .flatten()
                .any(|supported| options.contains(supported))
    }

    /// Whether this item carries EC2 capacity of ANY of the instance families a
    /// filter names. MULTI-valued, for the reason [`Self::supports_storage`] is.
    pub fn offers_family(&self, families: &[String]) -> bool {
        families.is_empty()
            || self.item.ec2_capacities.iter().flatten().any(|capacity| {
                capacity
                    .family
                    .as_ref()
                    .is_some_and(|family| families.contains(family))
            })
    }
}

/// The EC2 capacity one configuration publishes: one entry per instance FAMILY its
/// hardware is built out of, naming that family's whole host and how many of them
/// the configuration carries.
///
/// `Family` is "the family of the EC2 capacity" and `MaxSize` "the maximum size of
/// the EC2 capacity", so the two members split an instance type between them: the
/// family prefix is reported in `Family` and `MaxSize` carries the SIZE SUFFIX alone
/// (`24xlarge`, not `c5.24xlarge`), which is what makes an entry's instance type the
/// join of the two ([`capacity_instance_type`]) rather than one member repeating the
/// other.
///
/// Which families and how many hosts of each is the configuration's OWN published
/// capacity ([`CatalogConfiguration::capacities`]) — the hardware is built out of a
/// specific, small number of whole hosts of one or two families, so neither the
/// family set nor a quantity is projected from the instance types a generation runs.
/// The size each entry names is that family's whole host on this configuration's
/// hardware ([`published_host`]), which is the figure `Quantity` counts.
fn ec2_capacities(
    instance_types: &[OrderableInstanceTypeRecord],
    config: &CatalogConfiguration,
) -> Vec<EC2Capacity> {
    config
        .capacities
        .iter()
        .filter_map(|(family, quantity)| {
            let (max_size, _) = published_host(instance_types, config, family)?;
            Some(EC2Capacity {
                family: Some((*family).to_string()),
                max_size: Some(max_size),
                quantity: Some(quantity.to_string()),
            })
        })
        .collect()
}

/// The whole host of `family` on `config`'s hardware, as `(size suffix, vCPUs)`, or
/// `None` for a family that hardware runs no size of.
///
/// A published capacity names a family's largest size ([`whole_host`]) because one
/// instance of it IS one physical host, and the sizes a configuration runs are the
/// ones this service offers on its form factor and generation
/// ([`OrderableInstanceTypeRecord::is_offered_as`]) — so the size is read off that
/// table rather than written out per row, and a configuration can never publish
/// capacity of a family its own hardware does not run.
fn published_host(
    instance_types: &[OrderableInstanceTypeRecord],
    config: &CatalogConfiguration,
    family: &str,
) -> Option<(String, i32)> {
    instance_types
        .iter()
        .filter(|record| record.is_offered_as(config.item_class, config.generation))
        .filter_map(|record| {
            let instance_type = record.instance_type.instance_type.as_deref()?;
            let (prefix, size) = instance_type.split_once('.')?;
            match prefix == family {
                true => Some((
                    size.to_string(),
                    record.instance_type.vcp_us.unwrap_or_default(),
                )),
                false => None,
            }
        })
        .max_by_key(|(_, vcpus)| *vcpus)
}

/// How many vCPUs of EC2 capacity one configuration carries altogether: the vCPUs of
/// every whole host its published capacity names.
///
/// The total is the SUM of what the configuration publishes rather than a figure of
/// its own, so what this service charges a subscription on and reports as an
/// Outpost's subscribed capacity is the capacity the catalog publishes for the same
/// hardware (see [`CatalogItemRecord::capacity_vcpus`]).
fn configuration_capacity_vcpus(
    instance_types: &[OrderableInstanceTypeRecord],
    config: &CatalogConfiguration,
) -> i32 {
    config
        .capacities
        .iter()
        .filter_map(|(family, quantity)| {
            let (_, vcpus) = published_host(instance_types, config, family)?;
            Some(vcpus * quantity)
        })
        .sum()
}

/// The instance type one published EC2 capacity names, or `None` for a capacity
/// naming no family or no size.
///
/// An EC2 instance type is `<family>.<size>` and a published capacity reports those
/// two parts separately ([`ec2_capacities`]), so every reader that needs the type
/// itself — to look up what the catalog publishes for it, or to report what hardware
/// carrying that capacity is configured with — joins them HERE, and no reader has to
/// assume one member carries the other's part.
pub fn capacity_instance_type(capacity: &EC2Capacity) -> Option<String> {
    let family = capacity.family.as_deref()?;
    let max_size = capacity.max_size.as_deref()?;
    Some(format!("{family}.{max_size}"))
}

/// The whole catalog of items this service publishes, expanded from
/// [`CATALOG_ITEMS`] and ordered by `CatalogItemId`.
///
/// The order is by the published SKU so it is stable across processes — a page token
/// names a position in it, so the order a caller pages through must not depend on how
/// the table above happens to be written.
pub fn catalog_item_catalog() -> Vec<CatalogItemRecord> {
    // The catalog may only ever name values the model declares, so the table is
    // checked against the GENERATED value sets rather than trusted to agree with
    // them: a model that renames a class, a status, a storage option or a scaling
    // type trips this in every debug build instead of letting the catalog report an
    // unmodelled member.
    debug_assert!(
        CATALOG_ITEMS.iter().all(|config| {
            crate::ops::types::CATALOG_ITEM_CLASS_VALUES.contains(&config.item_class)
                && crate::ops::types::FORM_FACTOR_VALUES.contains(&config.item_class)
                && crate::ops::types::OUTPOST_GENERATION_VALUES.contains(&config.generation)
                && crate::ops::types::CATALOG_ITEM_STATUS_VALUES.contains(&config.item_status)
                && config
                    .supported_storage
                    .iter()
                    .all(|option| crate::ops::types::SUPPORTED_STORAGE_ENUM_VALUES.contains(option))
                && config.rack_scaling_type.is_none_or(|scaling| {
                    crate::ops::types::RACK_SCALING_TYPE_VALUES.contains(&scaling)
                })
        }),
        "every catalog configuration names a modelled class, status, storage option and \
         scaling type"
    );
    // A configuration carries S3 capacity exactly when it supports S3 storage: a
    // figure on hardware that supports none would be capacity nothing can provision,
    // and an S3-capable configuration with none would be hardware whose S3 storage
    // holds nothing.
    debug_assert!(
        CATALOG_ITEMS.iter().all(|config| {
            config.supported_storage.contains(&SUPPORTED_STORAGE_S3)
                == (config.s3_capacity_bytes > 0)
        }),
        "a configuration carries S3 capacity exactly when it supports S3 storage"
    );
    // A rack is published in the rack enclosure and a server in a form factor of its
    // own, and every configuration is hardware of some height: a row that mixed the
    // two up, or published hardware no rack unit high, would describe hardware that
    // cannot exist.
    debug_assert!(
        CATALOG_ITEMS.iter().all(|config| {
            config.rack_units > 0
                && (config.dimensions == DIMENSIONS_OUTPOST_RACK)
                    == (config.item_class == CATALOG_ITEM_CLASS_RACK)
        }),
        "a rack configuration is published in the rack enclosure, a server in its own \
         form factor, and every one of them is at least one rack unit high"
    );
    let instance_types = instance_type_specifications();
    // Every configuration publishes the capacity OF one piece of hardware: whole
    // hosts of one or two instance families its own hardware runs, each family named
    // once and at least one host of each. A row naming a family that hardware runs no
    // size of, or naming more families than one configuration is built out of, would
    // publish capacity no single piece of hardware carries.
    debug_assert!(
        CATALOG_ITEMS.iter().all(|config| {
            let families = config.capacities.len();
            (1..=MAX_PUBLISHED_FAMILIES).contains(&families)
                && config.capacities.iter().all(|(family, quantity)| {
                    *quantity >= 1
                        && published_host(&instance_types, config, family).is_some()
                        && config
                            .capacities
                            .iter()
                            .filter(|(other, _)| other == family)
                            .count()
                            == 1
                })
        }),
        "every configuration publishes whole hosts of one or two families its own \
         hardware runs, each family once"
    );
    let mut records: Vec<CatalogItemRecord> = CATALOG_ITEMS
        .iter()
        .map(|config| CatalogItemRecord {
            // Filled in once the catalog is in its published order, below.
            sequence: 0,
            capacity_vcpus: configuration_capacity_vcpus(&instance_types, config),
            s3_capacity_bytes: config.s3_capacity_bytes,
            generation: config.generation,
            // The class the configuration is published as, which is what
            // `ListCatalogItems$ItemClassFilter` selects on, held on the record as
            // well as reported on the item: the filter selects on the class the
            // catalog publishes the configuration as, so it reads the configuration's
            // own fact rather than a member back out of the projection.
            class: config.item_class,
            item: CatalogItem {
                catalog_item_id: Some(sku_code(&config.sku_seed())),
                item_status: Some(config.item_status.to_string()),
                ec2_capacities: Some(ec2_capacities(&instance_types, config)),
                power_kva: Some(config.power_kva),
                weight_lbs: Some(config.weight_lbs),
                supported_uplink_gbps: Some(config.supported_uplink_gbps.to_vec()),
                supported_storage: Some(
                    config
                        .supported_storage
                        .iter()
                        .map(|option| (*option).to_string())
                        .collect(),
                ),
                rack_scaling_type: config
                    .rack_scaling_type
                    .map(|scaling| scaling.to_string()),
                // What KIND of hardware the configuration is and how it is built:
                // facts every published configuration has an answer for, so each is
                // reported by every item (see `smithy-model/LOCAL-ADDITIONS.md` for
                // why the snapshot declares no member for them).
                item_class: Some(config.item_class.to_string()),
                current_type: Some(config.current_type.to_string()),
                dimensions: Some(config.dimensions.to_string()),
                rack_unit_height: Some(rack_unit_height(config.rack_units)),
                // The uplink speeds the configuration supports, which this member
                // reports as the Gbps list above does rather than as a second,
                // separately written list: one fact of the hardware, so the two can
                // never disagree.
                supported_uplink_gi_b: Some(config.supported_uplink_gbps.to_vec()),
            },
        })
        .collect();
    records.sort_by(|left, right| left.item.catalog_item_id.cmp(&right.item.catalog_item_id));
    debug_assert!(
        records
            .windows(2)
            .all(|pair| pair[0].item.catalog_item_id != pair[1].item.catalog_item_id),
        "no two catalog configurations are published under one SkuCode"
    );
    for (index, record) in records.iter_mut().enumerate() {
        record.sequence = u64::try_from(index).unwrap_or_default() + 1;
    }
    records
}
