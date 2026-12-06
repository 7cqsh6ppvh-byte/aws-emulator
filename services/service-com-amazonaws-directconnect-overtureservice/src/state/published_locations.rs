// SPDX-License-Identifier: CC0-1.0

//! The Direct Connect locations this emulator publishes, written as AWS publishes
//! them.
//!
//! `DescribeLocations` takes no input and no caller identity narrows it, so what it
//! answers is the public location list for the signed Region: catalog data, not caller
//! data and not account data. Every value AWS publishes for a location is WRITTEN on
//! that location's row here — its `locationCode`, its `locationName`, the delivery
//! partners it names, and each flat-rate billing mode it offers with the Regions that
//! mode's fee includes — because none of them follows from another. AWS publishes a
//! location for a whole building under that building's own code and name (`SNAP`,
//! `Switch SUPERNAP 8, Las Vegas, NV`) and a location for one colocation partner's
//! demarcation inside a shared building under a code suffixed with that partner's and
//! a name carrying the building and the partner's site (`EqSe2-WBE`), and a row has to
//! be able to carry either, so it carries the published strings themselves.
//!
//! What this module does NOT write down is anything two published lists of ONE location
//! would then be free to contradict: the order a row's port speeds are published in
//! ([`catalog_port_speeds`]), its MACsec speeds ([`mac_sec_port_speeds`]), the port
//! speeds each billing mode is offered on and the order its partners are published in
//! ([`published_providers`]) are all rendered from the row's own speeds and partner
//! membership.
//!
//! A flat-rate ladder is written as DISJOINT bands, never as an accumulation. A
//! flat-rate tier is a distance band: its fee covers the Regions THAT tier names, and
//! a Region a nearer tier already covers is not named again further up, so tier N+1
//! names the Regions that are farther out rather than tier N's list with more names
//! added. Writing a tier as "the tier below plus these" both repeats Regions a lower
//! fee covers and leaves every Region outside the writer's roster named by no tier at
//! all, which is why each tier below carries its own band and nothing is derived from
//! the tier under it.
//!
//! A ladder belongs to the LOCATION, not to the Region that answers it: the bands are
//! distances from where the location stands, so two locations of ONE Region publish
//! different ladders when they stand in different metros. The recorded `us-west-2`
//! response shows it — measured from the Oregon metro the nearest band is the
//! location's own Region, while measured from the Las Vegas metro the nearest band is
//! the Region next door and the location's own Region lands a band farther out. Each
//! ladder here is therefore named for the metros it is measured FROM, one name per band
//! set: two metros whose distance to every Region falls in the same bands publish ONE
//! set of bands, which the recording shows too — the Seattle metro site's five tiers,
//! the Hillsboro building's and the Portland building's name the same Regions tier for
//! tier, while the Las Vegas building's do not. A row carries the ladder of its own metro, with a shorter
//! ladder taking that same ladder's nearer bands unchanged.
//!
//! WHICH rows are recorded: the `us-west-2` elements this emulator has a recorded
//! `DescribeLocations` response for — the Seattle carrier hotel's two demarcations, the
//! Las Vegas building, the Hillsboro building, the TierPoint Seattle metro site and the
//! Portland building, with their codes, names, speeds, partner rosters and (for every
//! one of them but the two Seattle demarcations) all five flat-rate tiers'
//! `includedRegions`. That response also fixes how MANY locations the Region publishes
//! — ten — so writing a recorded row in means one CATALOGUED row of that Region
//! leaves; the ones that left were a second demarcation of the building the recorded
//! carrier-hotel rows already publish, the catalogued guess at the metro site the
//! recorded TierPoint row now publishes, and the catalogued guess at the main meet-me
//! room of the Portland building the recorded whole-building row now publishes. Every
//! other row, and every other metro's ladder, is CATALOGUED: written from the public
//! location and delivery-partner lists under the same published shape, so a later fixer
//! holding a recording for one of them should refine that row rather than read it as a
//! recorded fact.
//!
//! The rows deliberately span the class: locations published for a whole building and
//! for one partner's demarcation in it, port-speed sets with and without 100G and
//! 400G, locations with and without MACsec, partner rosters from a carrier hotel's
//! thirty names down to a handful at a metro site, a roster naming a delivery partner
//! no other row does, and locations publishing no flat-rate mode, one, and a full
//! five-tier ladder, in several Regions — including two locations of one Region whose
//! five-tier ladders are different, and a location whose full ladder is published on
//! ports faster than any it lands.

use super::*;

/// One flat-rate billing mode on a catalog row: the `BillingMode` it is published
/// under and the Regions that mode's fee includes, both as published.
struct CatalogFlatRateMode {
    /// A `BillingMode` value other than [`USAGE_BILLING_MODE`] — a flat-rate tier or
    /// a port-pair flat-rate tier.
    billing_mode: &'static str,
    /// The `includedRegions` the mode publishes, in published order.
    included_regions: &'static [&'static str],
}

/// One row of the catalog: one location AWS publishes a `Location` for.
struct CatalogLocation {
    /// The published `locationCode`, verbatim — a building's own code, or a building's
    /// code suffixed with a colocation partner's.
    code: &'static str,
    /// The published `locationName`, verbatim — the building alone, or the building
    /// and the partner's own site inside it.
    name: &'static str,
    /// The Region whose `DescribeLocations` answers this location.
    region: &'static str,
    /// The port speeds AWS lands here — a subset of [`DEDICATED_PORT_SPEEDS`], not all
    /// of it.
    port_speeds: &'static [&'static str],
    /// Whether MAC Security is offered here at all; which of [`Self::port_speeds`]
    /// carry it is [`mac_sec_port_speeds`].
    offers_mac_sec: bool,
    /// The delivery partners that deliver at this location.
    providers: ProviderPresence,
    /// The flat-rate billing modes published here, in published order; empty where
    /// only the usage-based mode is.
    flat_rate_modes: &'static [CatalogFlatRateMode],
}

/// The delivery partners the Seattle carrier hotel's two demarcations publish.
///
/// Recorded: both of its elements print these thirty names. Written out rather than
/// taken as "the whole roster", because the roster also admits partners that deliver
/// only elsewhere ([`DIRECT_CONNECT_PROVIDERS`]) and this building names none of them.
const WESTIN_BUILDING_PROVIDERS: ProviderPresence = &[
    "Pureport",
    "Beanfield Metroconnect",
    "ePLDT",
    "Datapipe",
    "Telstra",
    "Colt",
    "Verizon",
    "Console Connect",
    "Internet2",
    "Transtelco",
    "Megaport",
    "GTT",
    "Layer42",
    "Allstream",
    "Equinix, Inc.",
    "Zayo Group",
    "Masergy",
    "CenturyLink",
    "AT&T",
    "IX Reach",
    "Comcast",
    "Sprint",
    "XO Communications",
    "HopOne",
    "RCN",
    "PacketFabric",
    "Telus",
    "Arelion",
    "China Mobile International",
    "Epsilon",
];

/// The delivery partners the Las Vegas building publishes.
///
/// Recorded, and the row that shows a location's roster is its OWN: it names delivery
/// partners (`Crown Castle`, `Cox Business`) no other row in its Region does.
const SUPERNAP_8_PROVIDERS: ProviderPresence = &[
    "Verizon",
    "Megaport",
    "Zayo Group",
    "CenturyLink",
    "AT&T",
    "Crown Castle",
    "IX Reach",
    "Cox Business",
    "XO Communications",
];

/// The delivery partners the Hillsboro building publishes.
///
/// Recorded, and a second row showing a roster is the LOCATION's own rather than its
/// Region's: it names the delivery partners `Datapath.io GmbH` and `EdgeConneX`, which
/// no other row in its Region names.
const EDGE_CONNEX_HILLSBORO_PROVIDERS: ProviderPresence = &[
    "Datapath.io GmbH",
    "Megaport",
    "Zayo Group",
    "CenturyLink",
    "EdgeConneX",
    "Comcast",
    "Cox Business",
    "XO Communications",
    "Arelion",
];

/// The Pacific Northwest metros' tier 1: recorded — the nearest band, one Region wide,
/// and the Region it names is the location's OWN, because the Region's own data centres
/// are the nearest ones to a location in that Region's metro. Recorded alike from the
/// Hillsboro building, from the Seattle metro site and from the Portland building,
/// which is why ONE band set serves those metros.
const PACIFIC_NORTHWEST_TIER_1: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier1",
    included_regions: &["us-west-2"],
};

/// The Pacific Northwest metros' tier 2: recorded. A tier's Regions are published in
/// the catalog's own order and reach from the rest of the United States across the
/// Atlantic, which is why a tier's list is written rather than walked out of a Region
/// geography. It names no Region tier 1 covers, because the two fees cover different
/// Regions.
const PACIFIC_NORTHWEST_TIER_2: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier2",
    included_regions: &[
        "us-east-2",
        "eu-west-1",
        "us-east-1",
        "eu-west-2",
        "us-west-1",
    ],
};

/// The Pacific Northwest metros' tier 3: recorded — the band reaching the rest of
/// Canada, Europe, South America and the nearer Asia Pacific.
///
/// Its own band, not tier 2's with more Regions added: no Region tier 1 or tier 2
/// covers is named again here.
const PACIFIC_NORTHWEST_TIER_3: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier3",
    included_regions: &[
        "eu-north-1",
        "eu-west-3",
        "eu-central-1",
        "sa-east-1",
        "ap-northeast-3",
        "eu-south-1",
        "ap-northeast-1",
        "ca-central-1",
        "ca-west-1",
        "eu-south-2",
        "eu-central-2",
    ],
};

/// The Pacific Northwest metros' tier 4: recorded — the band reaching South Asia,
/// Africa, the rest of East Asia, South East Asia and Oceania, the Middle East's Israel
/// Region and Mexico.
///
/// Disjoint from every nearer tier, which is what makes the Asia Pacific Regions tier
/// 3 does not name land here rather than being repeated from it.
const PACIFIC_NORTHWEST_TIER_4: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier4",
    included_regions: &[
        "ap-south-1",
        "af-south-1",
        "ap-east-1",
        "ap-northeast-2",
        "ap-southeast-4",
        "mx-central-1",
        "ap-southeast-1",
        "ap-southeast-2",
        "il-central-1",
    ],
};

/// The Pacific Northwest metros' tier 5: recorded — the farthest band, the Regions no
/// nearer tier's fee covers.
///
/// The widest fee is still a band and not a catalog of every Region: it names the
/// Regions left over once tiers 1 to 4 have taken theirs.
const PACIFIC_NORTHWEST_TIER_5: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier5",
    included_regions: &[
        "ap-southeast-6",
        "me-south-1",
        "ap-southeast-7",
        "ap-southeast-3",
        "me-central-1",
        "ap-south-2",
        "ap-southeast-5",
        "ap-east-2",
    ],
};

/// The whole Pacific Northwest ladder, which the recorded Hillsboro building, the
/// recorded Seattle metro site and the recorded Portland building all publish.
const PACIFIC_NORTHWEST_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    PACIFIC_NORTHWEST_TIER_1,
    PACIFIC_NORTHWEST_TIER_2,
    PACIFIC_NORTHWEST_TIER_3,
    PACIFIC_NORTHWEST_TIER_4,
    PACIFIC_NORTHWEST_TIER_5,
];

/// The first tier of the Pacific Northwest ladder, for a location there offering that
/// alone.
const PACIFIC_NORTHWEST_FIRST_TIER: &[CatalogFlatRateMode] = &[PACIFIC_NORTHWEST_TIER_1];

/// The first two tiers of the Pacific Northwest ladder.
const PACIFIC_NORTHWEST_FIRST_TWO_TIERS: &[CatalogFlatRateMode] =
    &[PACIFIC_NORTHWEST_TIER_1, PACIFIC_NORTHWEST_TIER_2];

/// The first three tiers of the Pacific Northwest ladder.
const PACIFIC_NORTHWEST_FIRST_THREE_TIERS: &[CatalogFlatRateMode] = &[
    PACIFIC_NORTHWEST_TIER_1,
    PACIFIC_NORTHWEST_TIER_2,
    PACIFIC_NORTHWEST_TIER_3,
];

/// The Las Vegas metro's tier 1: recorded — one Region wide, and the Region it names is
/// NOT the location's own, because the nearest data centres to that metro are in the
/// Region next door.
const LAS_VEGAS_TIER_1: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier1",
    included_regions: &["us-west-1"],
};

/// The Las Vegas metro's tier 2: recorded — the band that reaches the rest of the
/// United States, across the Atlantic, and the location's OWN Region, which lies
/// farther from this metro than the Region tier 1 names.
const LAS_VEGAS_TIER_2: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier2",
    included_regions: &["us-east-2", "eu-west-1", "us-east-1", "us-west-2"],
};

/// The Las Vegas metro's tier 3: recorded — the band reaching the rest of Canada,
/// Europe, South America and the nearer Asia Pacific, which from this metro takes in
/// Regions the Pacific Northwest ladder bands farther out.
const LAS_VEGAS_TIER_3: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier3",
    included_regions: &[
        "eu-north-1",
        "eu-west-3",
        "eu-central-1",
        "sa-east-1",
        "ap-northeast-3",
        "eu-west-2",
        "eu-south-1",
        "ap-northeast-1",
        "ap-southeast-1",
        "ca-central-1",
        "ca-west-1",
        "eu-south-2",
        "eu-central-2",
    ],
};

/// The Las Vegas metro's tier 4: recorded — the band reaching South Asia, Africa, the
/// rest of East Asia and Oceania, the Middle East's Israel Region and Mexico.
const LAS_VEGAS_TIER_4: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier4",
    included_regions: &[
        "ap-south-1",
        "af-south-1",
        "ap-east-1",
        "ap-south-2",
        "ap-northeast-2",
        "ap-southeast-4",
        "mx-central-1",
        "ap-southeast-2",
        "il-central-1",
    ],
};

/// The Las Vegas metro's tier 5: recorded — the farthest band, the Regions no nearer
/// tier's fee covers.
const LAS_VEGAS_TIER_5: CatalogFlatRateMode = CatalogFlatRateMode {
    billing_mode: "FlatRateTier5",
    included_regions: &[
        "ap-southeast-6",
        "me-south-1",
        "ap-southeast-7",
        "ap-southeast-3",
        "me-central-1",
        "ap-southeast-5",
        "ap-east-2",
    ],
};

/// The whole Las Vegas ladder, which the recorded Las Vegas building publishes.
const LAS_VEGAS_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    LAS_VEGAS_TIER_1,
    LAS_VEGAS_TIER_2,
    LAS_VEGAS_TIER_3,
    LAS_VEGAS_TIER_4,
    LAS_VEGAS_TIER_5,
];

/// The Northern Virginia ladder, measured from the metro the catalog's `us-east-1`
/// locations stand in: catalogued, one tier per step out from the location.
const NORTHERN_VIRGINIA_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier1",
        included_regions: &["us-east-2"],
    },
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier2",
        included_regions: &["us-east-1", "us-west-2", "eu-west-1", "ca-central-1"],
    },
];

/// The first tier of the Northern Virginia ladder.
const NORTHERN_VIRGINIA_FIRST_TIER: &[CatalogFlatRateMode] = &[CatalogFlatRateMode {
    billing_mode: "FlatRateTier1",
    included_regions: &["us-east-2"],
}];

/// The Chicago ladder, measured from the metro the catalog's `us-east-2` locations
/// stand in: catalogued.
const CHICAGO_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier1",
        included_regions: &["us-east-1"],
    },
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier2",
        included_regions: &["us-east-2", "us-west-2", "eu-west-1", "ca-central-1"],
    },
];

/// The San Jose ladder, measured from the metro the catalog's `us-west-1` location
/// stands in: catalogued.
const SAN_JOSE_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier1",
        included_regions: &["us-west-2"],
    },
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier2",
        included_regions: &["us-west-1", "us-east-1", "us-east-2", "eu-west-1"],
    },
];

/// The London ladder, measured from the metro the catalog's `eu-west-2` locations
/// stand in: catalogued, and the one that shows a location can publish a port-pair
/// flat-rate mode — `BillingMode` carries `PortPairFlatRateTier1` ..
/// `PortPairFlatRateTier5` beside the per-port tiers
/// (`smithy_query(query="shape",shape="BillingMode")`).
const LONDON_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier1",
        included_regions: &["eu-west-1"],
    },
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier2",
        included_regions: &["eu-west-2", "eu-central-1", "eu-north-1", "us-east-1"],
    },
    CatalogFlatRateMode {
        billing_mode: "PortPairFlatRateTier1",
        included_regions: &["eu-west-1"],
    },
];

/// The Frankfurt ladder, measured from the metro the catalog's `eu-central-1`
/// locations stand in: catalogued.
const FRANKFURT_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier1",
        included_regions: &["eu-west-1"],
    },
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier2",
        included_regions: &["eu-central-1", "eu-west-2", "eu-north-1", "us-east-1"],
    },
];

/// The Singapore ladder, measured from the metro the catalog's `ap-southeast-1`
/// location stands in: catalogued.
const SINGAPORE_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[CatalogFlatRateMode {
    billing_mode: "FlatRateTier1",
    included_regions: &["ap-southeast-2"],
}];

/// The Tokyo ladder, measured from the metro the catalog's `ap-northeast-1` locations
/// stand in: catalogued.
const TOKYO_FLAT_RATE_LADDER: &[CatalogFlatRateMode] = &[
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier1",
        included_regions: &["ap-northeast-2"],
    },
    CatalogFlatRateMode {
        billing_mode: "FlatRateTier2",
        included_regions: &[
            "ap-northeast-1",
            "ap-southeast-1",
            "ap-southeast-2",
            "us-west-2",
        ],
    },
];

/// A location that publishes the usage-based mode alone.
const NO_FLAT_RATE_MODES: &[CatalogFlatRateMode] = &[];

/// The Direct Connect locations this emulator publishes, one row per published
/// `Location`.
const BUILT_IN_LOCATIONS: &[CatalogLocation] = &[
    CatalogLocation {
        code: "EqDC2-EQ",
        name: "Equinix DC2, Ashburn, VA | Equinix, DC2, Ashburn, VA",
        region: "us-east-1",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &[
            "Pureport",
            "Datapipe",
            "Telstra",
            "Colt",
            "Verizon",
            "Console Connect",
            "Internet2",
            "Megaport",
            "GTT",
            "Allstream",
            "Equinix, Inc.",
            "Zayo Group",
            "Masergy",
            "CenturyLink",
            "AT&T",
            "IX Reach",
            "Comcast",
            "Sprint",
            "XO Communications",
            "HopOne",
            "RCN",
            "PacketFabric",
            "Arelion",
            "China Mobile International",
            "Epsilon",
        ],
        flat_rate_modes: NORTHERN_VIRGINIA_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        code: "EqDC2-DRT",
        name: "Equinix DC2, Ashburn, VA | Digital Realty, IAD38, Ashburn, VA",
        region: "us-east-1",
        port_speeds: &["1G", "10G"],
        offers_mac_sec: false,
        providers: &[
            "Telstra",
            "Colt",
            "Verizon",
            "Megaport",
            "GTT",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "Comcast",
            "PacketFabric",
            "Arelion",
        ],
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
    CatalogLocation {
        // A location published for a whole building: the operator's own code and the
        // building alone, with no partner suffix and no partner site.
        code: "CSDC1",
        name: "CoreSite DC1, Reston, VA",
        region: "us-east-1",
        port_speeds: &["1G", "10G"],
        offers_mac_sec: false,
        providers: &[
            "Internet2",
            "Megaport",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "PacketFabric",
            "Arelion",
        ],
        flat_rate_modes: NORTHERN_VIRGINIA_FIRST_TIER,
    },
    CatalogLocation {
        code: "EqCh2-EQ",
        name: "Equinix CH2, Chicago, IL | Equinix, CH2, Chicago, IL",
        region: "us-east-2",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &[
            "Datapipe",
            "Telstra",
            "Colt",
            "Verizon",
            "Console Connect",
            "Internet2",
            "Megaport",
            "GTT",
            "Allstream",
            "Equinix, Inc.",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "IX Reach",
            "Comcast",
            "Sprint",
            "PacketFabric",
            "Telus",
            "Arelion",
            "Epsilon",
        ],
        flat_rate_modes: CHICAGO_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        code: "EqCh2-CL",
        name: "Equinix CH2, Chicago, IL | Cologix, CHI1, Chicago, IL",
        region: "us-east-2",
        port_speeds: &["1G", "10G", "100G", "400G"],
        offers_mac_sec: true,
        providers: &[
            "Megaport",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "Comcast",
            "PacketFabric",
            "Telus",
            "Arelion",
        ],
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
    CatalogLocation {
        // Recorded: a demarcation in a shared building, published under the building's
        // code suffixed with the colocation partner's and a name carrying both.
        code: "EqSe2-EQ",
        name: "Westin Building Exchange, Seattle, WA | Equinix, SE2, Seattle, WA",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: WESTIN_BUILDING_PROVIDERS,
        // Recorded: this demarcation publishes the usage-based mode alone.
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
    CatalogLocation {
        // Recorded: the building's own meet-me room, named by its site designation
        // rather than by the building again.
        code: "EqSe2-WBE",
        name: "Westin Building Exchange, Seattle, WA | Westin Building Exchange - SEA10 - Main FMMR, Seattle, WA",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G", "400G"],
        offers_mac_sec: true,
        providers: WESTIN_BUILDING_PROVIDERS,
        // Recorded: this demarcation publishes the usage-based mode alone.
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
    CatalogLocation {
        // Recorded: a location published for a whole building — an unsuffixed code and
        // the building alone, a roster naming delivery partners no other row in this
        // Region does, and the full five-tier ladder. Recorded third in this Region's
        // list, right after the carrier hotel's two demarcations, which is why the
        // table's order is the published one.
        code: "SNAP",
        name: "Switch SUPERNAP 8, Las Vegas, NV",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: SUPERNAP_8_PROVIDERS,
        // Recorded: the ladder measured from THIS location's metro, whose nearest band
        // is the Region next door rather than its own.
        flat_rate_modes: LAS_VEGAS_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        // Recorded: the Hillsboro building, published for the whole building under the
        // operator's own code, with a roster naming two delivery partners no other row
        // in this Region does.
        code: "ECPO1",
        name: "EdgeConnex, Hillsboro, OR",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: EDGE_CONNEX_HILLSBORO_PROVIDERS,
        // Recorded: the ladder measured from THIS location's metro, whose nearest band
        // is the location's own Region — a different five-tier ladder from the one the
        // Las Vegas building in the same Region publishes.
        flat_rate_modes: PACIFIC_NORTHWEST_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        // Recorded: a metro site published for the whole building, landing nothing
        // faster than 10G and still publishing the full five-tier ladder — the row that
        // shows a flat-rate mode's port speeds are the MODE's and not the location's,
        // since its tiers are published on 10G and 100G while the location lands only
        // 1G and 10G. It replaces the catalogued guess at this same site, whose code,
        // name, roster and missing ladder the recording corrects.
        code: "TPS19",
        name: "TierPoint, Seattle, WA",
        region: "us-west-2",
        port_speeds: &["1G", "10G"],
        // Recorded: MACsec on its one eligible port, 10G.
        offers_mac_sec: true,
        // Recorded, and the roster entry no other row names: the site's own operator.
        providers: &[
            "Verizon",
            "Zayo Group",
            "TierPoint",
            "AT&T",
            "XO Communications",
            "Arelion",
        ],
        // Recorded: the bands measured from the Seattle metro, which name the same
        // Regions tier for tier as the Hillsboro building's — one band set for both of
        // this Region's Pacific Northwest metros.
        flat_rate_modes: PACIFIC_NORTHWEST_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        // Recorded: the Portland carrier hotel published for the WHOLE building — an
        // unsuffixed code and the building alone as its name — right after the metro
        // site in this Region's published order. It replaces the catalogued guess at
        // this same building's main meet-me room, which the recording publishes as this
        // whole-building row instead.
        code: "PEH51",
        name: "Pittock Block, Portland, OR",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G"],
        // Recorded: MACsec on its two eligible ports, 10G and 100G.
        offers_mac_sec: true,
        // Recorded, and the row that fixes where one roster name sits: it publishes the
        // delivery partner the Hillsboro building also names AHEAD of `Verizon`, which
        // is why that name stands where it does in [`DIRECT_CONNECT_PROVIDERS`].
        providers: &[
            "Datapath.io GmbH",
            "Verizon",
            "Allstream",
            "Zayo Group",
            "AT&T",
            "XO Communications",
            "Arelion",
        ],
        // Recorded: the bands measured from this metro, which name the same Regions
        // tier for tier as the Hillsboro building's and the Seattle metro site's.
        flat_rate_modes: PACIFIC_NORTHWEST_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        // Catalogued: a demarcation in a second Seattle building. One INFERENCE, not a
        // recorded fact, shapes this row: it publishes the usage-based mode alone
        // because both RECORDED demarcations of the carrier hotel in its own metro do.
        // A later fixer holding a recording for this location should read it as a guess.
        code: "EqSe3-EQ",
        name: "Equinix SE3, Seattle, WA | Equinix, SE3, Seattle, WA",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &[
            "Telstra",
            "Colt",
            "Verizon",
            "Console Connect",
            "Internet2",
            "Megaport",
            "GTT",
            "Allstream",
            "Equinix, Inc.",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "Comcast",
            "PacketFabric",
            "Telus",
            "Arelion",
        ],
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
    CatalogLocation {
        code: "FlexHB1",
        name: "Flexential Hillsboro, Hillsboro, OR",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G", "400G"],
        offers_mac_sec: true,
        providers: &[
            "Megaport",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "PacketFabric",
            "Telus",
            "Arelion",
        ],
        flat_rate_modes: PACIFIC_NORTHWEST_FIRST_TWO_TIERS,
    },
    CatalogLocation {
        code: "Pittock-OPX",
        name: "Pittock Block, Portland, OR | Opus Interactive, Pittock Block, Portland, OR",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &[
            "Colt",
            "Megaport",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "Comcast",
            "PacketFabric",
            "Telus",
        ],
        flat_rate_modes: PACIFIC_NORTHWEST_FIRST_TIER,
    },
    CatalogLocation {
        code: "T5PDX",
        name: "T5@Portland, Hillsboro, OR",
        region: "us-west-2",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &["Megaport", "Zayo Group", "CenturyLink", "PacketFabric"],
        flat_rate_modes: PACIFIC_NORTHWEST_FIRST_THREE_TIERS,
    },
    CatalogLocation {
        code: "EqSV5",
        name: "Equinix SV5, San Jose, CA",
        region: "us-west-1",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &[
            "Pureport",
            "ePLDT",
            "Telstra",
            "Colt",
            "Verizon",
            "Console Connect",
            "Internet2",
            "Transtelco",
            "Megaport",
            "GTT",
            "Layer42",
            "Equinix, Inc.",
            "Zayo Group",
            "CenturyLink",
            "AT&T",
            "IX Reach",
            "Comcast",
            "PacketFabric",
            "Arelion",
            "China Mobile International",
            "Epsilon",
        ],
        flat_rate_modes: SAN_JOSE_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        code: "EqLD5-EQ",
        name: "Equinix LD5, Slough, UK | Equinix, LD5, Slough, UK",
        region: "eu-west-2",
        port_speeds: &["1G", "10G", "100G", "400G"],
        offers_mac_sec: true,
        providers: &[
            "Telstra",
            "Colt",
            "Verizon",
            "Console Connect",
            "Megaport",
            "GTT",
            "Equinix, Inc.",
            "Zayo Group",
            "Masergy",
            "CenturyLink",
            "IX Reach",
            "Arelion",
            "China Mobile International",
            "Epsilon",
        ],
        flat_rate_modes: LONDON_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        code: "EqLD5-THN",
        name: "Equinix LD5, Slough, UK | Telehouse, North Two, London, UK",
        region: "eu-west-2",
        port_speeds: &["1G", "10G"],
        offers_mac_sec: false,
        providers: &[
            "Colt",
            "Verizon",
            "Megaport",
            "GTT",
            "CenturyLink",
            "IX Reach",
            "Arelion",
            "Epsilon",
        ],
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
    CatalogLocation {
        code: "EqFR5-EQ",
        name: "Equinix FR5, Frankfurt, DE | Equinix, FR5, Frankfurt, DE",
        region: "eu-central-1",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &[
            "Telstra",
            "Colt",
            "Verizon",
            "Console Connect",
            "Megaport",
            "GTT",
            "Equinix, Inc.",
            "Zayo Group",
            "Masergy",
            "CenturyLink",
            "IX Reach",
            "Arelion",
            "Epsilon",
        ],
        flat_rate_modes: FRANKFURT_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        code: "EqFR5-ITX",
        name: "Equinix FR5, Frankfurt, DE | Interxion, FRA6, Frankfurt, DE",
        region: "eu-central-1",
        port_speeds: &["1G", "10G"],
        offers_mac_sec: false,
        providers: &[
            "Colt",
            "Verizon",
            "Megaport",
            "GTT",
            "CenturyLink",
            "IX Reach",
            "Arelion",
        ],
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
    CatalogLocation {
        code: "EqSG2",
        name: "Equinix SG2, Singapore",
        region: "ap-southeast-1",
        port_speeds: &["1G", "10G"],
        offers_mac_sec: false,
        providers: &[
            "ePLDT",
            "Telstra",
            "Colt",
            "Console Connect",
            "Megaport",
            "Equinix, Inc.",
            "IX Reach",
            "Arelion",
            "China Mobile International",
            "Epsilon",
        ],
        flat_rate_modes: SINGAPORE_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        code: "EqTY2-EQ",
        name: "Equinix TY2, Tokyo, JP | Equinix, TY2, Tokyo, JP",
        region: "ap-northeast-1",
        port_speeds: &["1G", "10G", "100G"],
        offers_mac_sec: true,
        providers: &[
            "ePLDT",
            "Telstra",
            "Colt",
            "Console Connect",
            "Megaport",
            "Equinix, Inc.",
            "Masergy",
            "IX Reach",
            "Arelion",
            "China Mobile International",
            "Epsilon",
        ],
        flat_rate_modes: TOKYO_FLAT_RATE_LADDER,
    },
    CatalogLocation {
        code: "EqTY2-NTT",
        name: "Equinix TY2, Tokyo, JP | NTT Communications, Otemachi, Tokyo, JP",
        region: "ap-northeast-1",
        port_speeds: &["1G", "10G", "100G", "400G"],
        offers_mac_sec: true,
        providers: &[
            "Telstra",
            "Colt",
            "Console Connect",
            "Megaport",
            "IX Reach",
            "Arelion",
            "China Mobile International",
        ],
        flat_rate_modes: NO_FLAT_RATE_MODES,
    },
];

/// The catalog [`BUILT_IN_LOCATIONS`] describes, in the order it publishes them.
///
/// One record per published location, carrying that location's own published code and
/// name; its port speeds in [`catalog_port_speeds`] order; its partners narrowed to
/// the roster's published order ([`published_providers`]), so one order covers the
/// whole catalog; and its flat-rate modes with the Regions each one includes, as
/// published. The ORDER is the table's own, because the order AWS lists a Region's
/// locations in is published data too: the recorded `us-west-2` response lists the
/// carrier hotel's two demarcations and then the Las Vegas building, which is not the
/// order their codes sort in.
pub fn built_in_location_catalog() -> Vec<LocationRecord> {
    BUILT_IN_LOCATIONS
        .iter()
        .map(|location| LocationRecord {
            location_code: location.code.to_string(),
            location_name: location.name.to_string(),
            region: location.region.to_string(),
            available_port_speeds: catalog_port_speeds(location.port_speeds),
            available_providers: published_providers(location.providers),
            offers_mac_sec: location.offers_mac_sec,
            flat_rate_modes: location
                .flat_rate_modes
                .iter()
                .map(|mode| LocationFlatRateMode {
                    billing_mode: mode.billing_mode.to_string(),
                    included_regions: mode
                        .included_regions
                        .iter()
                        .map(|region| (*region).to_string())
                        .collect(),
                })
                .collect(),
        })
        .collect()
}
