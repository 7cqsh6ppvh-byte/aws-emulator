// SPDX-License-Identifier: CC0-1.0

//! The published identity the catalog's library and its Security Hub controls are served
//! with.
//!
//! The rule under test: the Control Catalog is an Amazon Web Services-published,
//! account- and Region-independent read-only publication — its ARNs carry neither an
//! account nor a Region
//! (`smithy_query(query="shape", shape="DomainArn,ObjectiveArn,ControlArn",
//! model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`)
//! — so every entry it publishes is served under the catalog's OWN opaque identifier and
//! with the catalog's own publication instants, not under an identifier or a date of the
//! emulator's making. Five consequences each have a test below:
//!
//! 1. A domain, an objective or a common control whose published identifier the catalog
//!    records is served under `arn:{PARTITION}:controlcatalog:::{KIND}/{IDENTIFIER}`, with
//!    its published name, and an objective or common control reports the published ARN and
//!    name of the domain it belongs to (`ObjectiveSummary.Domain` is the "domain that the
//!    objective belongs to").
//! 2. The same entry is enumerated with the catalog's published WORDING, and the whole
//!    recorded set is enumerated whatever page size the caller walks the listing with:
//!    `MaxResults`/`NextToken` page the publication, they do not select which of it is
//!    published.
//! 3. The common-control library is published as a WHOLE, so every domain, objective and
//!    common control carries one publication instant as `CreateTime` and, unrevised,
//!    the same instant as `LastUpdateTime` — an entry is not dated by its position in
//!    the library.
//! 4. A published identifier is usable as the key it exists to be: a domain ARN harvested
//!    from `ListDomains` narrows `ListObjectives` to the objectives published under that
//!    domain, and each of those objective ARNs narrows `ListCommonControls` to the common
//!    controls published under it, so the whole walk resolves on published ARNs alone.
//! 5. The taxonomy listings carry ONE row per published entry, each describing itself: no
//!    two rows of the taxonomy share a name or a paragraph.
//!
//! A further test covers the control side of the same rule: the Security Hub-implemented
//! controls the catalog publishes under their `SH.` designators are served under their
//! published control ARNs and, having been released together, with one release instant.
//!
//! The last three tests carry the WORDING half of the rule across every kind the catalog
//! publishes — domain, objective, common control and control: an entry whose published
//! description the catalog records is served with that text, character for character,
//! with ONE such text wherever the catalog reports the entry (an unfiltered listing,
//! the filter that narrows to its parent, and, for a control, the read that resolves its
//! ARN), and under the one ARN the catalog publishes it under. A description composed from
//! the entry's subject, and a published paragraph served under a neighbouring entry's ARN,
//! are what those three tests refuse.
//!
//! Each test is a TABLE spanning the class rather than one entry picked by hand: the rows
//! differ in catalog kind (domain, objective, common control), in whether the entry's
//! published identifier is recorded, and — for the generated rows — cover every entry the
//! three library listings serve.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::control_catalog::{at_path, catalog_arn, catalog_kind_arn, drain, Emulator};

/// One entry of the library whose published identity the catalog records.
///
/// Source: the Control Catalog's own published ontology — the ARN
/// `arn:{PARTITION}:controlcatalog:::domain/{identifier}`,
/// `arn:{PARTITION}:controlcatalog:::objective/{identifier}`,
/// `arn:{PARTITION}:controlcatalog:::common-control/{identifier}` or
/// `arn:{PARTITION}:controlcatalog:::control/{identifier}` it names the entry by, and the
/// name it publishes for it. `domain` is the name of the domain an objective or a common
/// control belongs to, and `None` for a domain or a control itself. `description` is the
/// paragraph the catalog publishes for the entry, as a recorded response of the listings
/// quotes it, and `None` for an entry whose recorded quote is clipped or absent — so no
/// paragraph is written here that the publication's own wording does not carry; such an
/// entry still has to be served with a description, which the test below checks separately.
///
/// `pub(crate)`: the ONE table of published catalog text this test target holds, read by
/// the sibling common-control suite too rather than copied beside it.
pub(crate) struct PublishedEntry {
    pub(crate) kind: &'static str,
    pub(crate) identifier: &'static str,
    pub(crate) name: &'static str,
    pub(crate) domain: Option<&'static str>,
    pub(crate) description: Option<&'static str>,
}

/// The `domain` kind, as a catalog ARN spells it.
///
/// `pub(crate)`: read by the sibling ontology suite, which reads the domain rows of the
/// table below as the published domain set.
pub(crate) const DOMAIN: &str = "domain";
/// The `objective` kind, as a catalog ARN spells it.
const OBJECTIVE: &str = "objective";
/// The `common-control` kind, as a catalog ARN spells it.
pub(crate) const COMMON_CONTROL: &str = "common-control";
/// The `control` kind, as a catalog ARN spells it.
const CONTROL: &str = "control";

/// The name of the domain the published objectives below belong to.
const ASSET_MANAGEMENT: &str = "Asset management";
/// The name of the domain the change-management common controls below belong to.
const SECURE_DEVELOPMENT_LIFECYCLE: &str = "Secure development lifecycle and change management";
/// The name of the domain the business-continuity objectives below belong to.
const BUSINESS_CONTINUITY_AND_RECOVERY: &str = "Business continuity and recovery";
/// The name of the domain the data-classification objective below belongs to.
const DATA_PROTECTION: &str = "Data protection";

/// Library entries whose published identity the catalog records, spanning all three kinds
/// the library listings serve and, within the objectives and common controls, entries under
/// a parent domain that is itself recorded here as well as entries published under a
/// different domain. The domain and objective rows span entries whose published paragraph a
/// recorded listing response quotes as well as entries the catalog identifies and names
/// without this project holding their paragraph. The common-control rows additionally span
/// the objectives of four domains, published descriptions of one, two, three and five
/// sentences, and records whose published paragraph is not recorded at all.
///
/// `pub(crate)`: read by the sibling common-control suite, which cross-checks the
/// common-control rows through an objective filter as well.
pub(crate) const PUBLISHED_ENTRIES: &[PublishedEntry] = &[
    PublishedEntry {
        kind: DOMAIN,
        identifier: "d4msesd9vvmzmmuvlv06m92uq",
        name: ASSET_MANAGEMENT,
        domain: None,
        description: Some(
            "This control domain focuses on asset management and the systematic tracking \
             and maintenance of physical or digital assets throughout their lifecycle, \
             including acquisition, utilization, and disposal. This reduces risks related \
             to accidents, malfunctions, and other issues that may cause damage to \
             property or harm to people.",
        ),
    },
    PublishedEntry {
        kind: DOMAIN,
        identifier: "33mjpzadrlwo1by3c1012ai5i",
        name: BUSINESS_CONTINUITY_AND_RECOVERY,
        domain: None,
        description: Some(
            "This control domain focuses on planning and preparation of procedures and \
             resources to ensure the continued operation of critical business functions \
             in the event of a disruption, and to facilitate the recovery of normal \
             operations afterwards.",
        ),
    },
    PublishedEntry {
        kind: DOMAIN,
        identifier: "884eyhr622uy73h6i1mjb9lfb",
        name: DATA_PROTECTION,
        domain: None,
        description: Some(
            "This control domain focuses on data protection measures and practices used \
             to safeguard information, including confidentiality, integrity, and \
             availability, while ensuring compliance with applicable laws and regulations \
             governing data handling, cryptography, and encryption key management. This \
             supports an organization's ability to safeguard important information from \
             corruption, compromise, or loss.",
        ),
    },
    PublishedEntry {
        kind: DOMAIN,
        identifier: "avh1ncrx6oyndrbsv0rfywvat",
        name: "Identity and access management",
        domain: None,
        description: Some(
            "This control domain focuses on identity and access management (IAM) policies \
             and technologies used to control and manage access to digital resources, \
             systems, and data based on the identity and roles of users and devices.",
        ),
    },
    // Two further domains the catalog names by the identifier recorded here and whose
    // published paragraph a recorded `ListDomains` response quotes in full.
    PublishedEntry {
        kind: DOMAIN,
        identifier: "acslzu9jr992jv4hjejegjnf0",
        name: "Incident management",
        domain: None,
        description: Some(
            "This control domain focuses on incident management processes including, \
             identifying, analyzing, and resolving security incidents, to restore normal \
             operations quickly and reduce the risk of adverse impact to business \
             operations.",
        ),
    },
    PublishedEntry {
        kind: DOMAIN,
        identifier: "1yz9ep0ymkt1vufn0y3kyyhzv",
        name: "Legal",
        domain: None,
        description: Some(
            "This control domain focuses on legal matters encompassing practices, \
             systems, or actions that are in accordance with established laws and \
             regulations.",
        ),
    },
    // A domain the catalog names by the identifier recorded here and whose published
    // paragraph a recorded `ListDomains` response quotes in full.
    PublishedEntry {
        kind: DOMAIN,
        identifier: "2oc9yao2szxsquya737481hw9",
        name: "Network security",
        domain: None,
        description: Some(
            "This control domain focuses on the practices and technologies used to \
             protect computer networks from unauthorized access, attacks, and data \
             breaches, while ensuring confidentiality, integrity, and availability of \
             network resources.",
        ),
    },
    // A domain the catalog names by the identifier recorded here, whose published
    // paragraph a recorded `ListDomains` response quotes in full: the risk-management and
    // vulnerability-management narrative.
    PublishedEntry {
        kind: DOMAIN,
        identifier: "70qzkmyi2s3oxheokg6jqqiy7",
        name: "Risk management and security assessments",
        domain: None,
        description: Some(
            "This control domain focuses on managing IT risks, vulnerability management, \
             and security testing programs for identifying, prioritizing, and addressing \
             security threats and vulnerabilities in systems, applications, and networks. \
             This involves conducting different types of security assessments and \
             monitoring of the organization's infrastructure and software to identify \
             risks, threats, and vulnerabilities to reduce the risk of attacks and \
             exploitation by malicious actors.",
        ),
    },
    // The two further domains a recorded `ListDomains` response quotes the paragraph of:
    // the one about how systems and software are developed, changed and configured, and
    // the one about the security program itself.
    PublishedEntry {
        kind: DOMAIN,
        identifier: "eyrstdrz8kmo28x5j8vgal6au",
        name: SECURE_DEVELOPMENT_LIFECYCLE,
        domain: None,
        description: Some(
            "This control domain focuses on system and software development, change, and \
             configuration management processes used to plan, design, develop, test, \
             implement, and maintain software and systems, while ensuring that changes \
             are managed effectively and do not negatively impact environment stability \
             or security.",
        ),
    },
    PublishedEntry {
        kind: DOMAIN,
        identifier: "bqimrxnye01kph8z4lvy0ndp8",
        name: "Security strategy, governance, and compliance",
        domain: None,
        description: Some(
            "This control domain focuses on security strategies and program management, \
             including development and maintenance of security governance policies, \
             security awareness and training programs, and acceptable use policies. It \
             also includes compliance program management ensuring that organizations \
             comply with relevant regulations and industry standards.",
        ),
    },
    // Two further domains whose published paragraph a recorded `ListDomains` response
    // quotes in full: the one about the records activity leaves, and the one about the
    // premises and equipment that hold it.
    PublishedEntry {
        kind: DOMAIN,
        identifier: "996b3qixyfm57kat9vwwu8hy1",
        name: "Log monitoring and accountability",
        domain: None,
        description: Some(
            "This control domain focuses on the organization's ability to maintain \
             complete and accurate audit and security log records to reduce the risk of \
             fraud, unauthorized access and modification of data, and data loss, theft, \
             or misuse. This involves establishing logging criteria and thresholds, \
             maintaining logs in accordance with data backup and retention policies and \
             procedures, integrating monitoring processes with the organization's \
             incident response function, and securely purging audit and log records at \
             the end of their lifecycle.",
        ),
    },
    PublishedEntry {
        kind: DOMAIN,
        identifier: "bn9ck1b74fp4b4wdysq0fanpc",
        name: "Physical security",
        domain: None,
        description: Some(
            "This control domain focuses on physical security measures and practices used \
             to protect physical assets, such as buildings and equipment, from \
             unauthorized access, theft, damage, or interference.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "ad11p1961s8erra9m185wa1nn",
        name: "Asset inventory management",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "This control objective focuses on maintaining an accurate and up-to-date \
             inventory of assets, including hardware, software, and data, to protect \
             organization investments from harm or loss.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "90gifwthorhxhxq7m0rtss98u",
        name: "Asset classification",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "This control objective focuses on classifying assets based on their value, \
             sensitivity, and criticality to the organization to manage investment risk \
             and unauthorized access to assets and information.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "3frxxgl64u9kzttiuheywykf7",
        name: "Asset maintenance",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "This control objective focuses on maintaining the availability and integrity \
             of assets, including performance management, regular maintenance, and repairs \
             to protect and extract the maximum value of the organization's IT investments.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "5ve4jodybrg8wnky75fp50sbf",
        name: "Asset lifecycle management",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "This control objective focuses on managing assets throughout their entire \
             lifecycle, including acquisition, deployment, use, and retirement. This helps \
             manage risks associated with asset costs by ensuring optimum asset \
             productivity, performance, efficiency, and profitability.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "ags5wgkyvwriix77zegtwhyo9",
        name: "Asset loss prevention, response, and recovery",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "This control objective focuses on preventing asset loss, and responding to \
             and recovering lost, stolen, or damaged assets to contribute to the \
             organization's profitability by reducing losses.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "14qj3s9axkdma059lhktc14dx",
        name: "Change management",
        domain: Some(SECURE_DEVELOPMENT_LIFECYCLE),
        description: None,
    },
    // The objectives the catalog publishes under the data protection domain: the
    // classification of data and the handling that follows from it, whose paragraph a
    // recorded `ListObjectives` response quotes in full, and two more that response names
    // and identifies without quoting their paragraph.
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "ckq1iu6726fp2eyp3zhbctae4",
        name: "Data classification and handling",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "This control objective focuses on the classification of data based on its \
             sensitivity and implementation of appropriate controls for handling and \
             protecting data based on its classification. This includes data handling \
             procedures, access controls, and data loss prevention (DLP) solutions to \
             minimize the risk of data loss, corruption, or compromise.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "b25jm3r1yz5pci8y4xkc95aeu",
        name: "Data integrity",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "This control objective focuses on data integrity, such as data validation, \
             checksum verification, and digital signing, to ensure data is reliable and \
             traceable to origin.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "dn3wq6cvz5qfa1wjmjmtq6daq",
        name: "Data retention and disposal",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "This control objective focuses on the implementation of policies for \
             retaining and disposing of data in a secure and compliant manner. This \
             includes securely deleting data from storage devices, wiping data from \
             devices before disposal, and establishing retention periods for different \
             types of data.",
        ),
    },
    // Two more objectives of the data protection domain a recorded `ListObjectives`
    // response identifies: the backup objective, whose name and paragraph it quotes in
    // full, and the one objective it publishes for encryption of data in transit AND at
    // rest, whose paragraph it does not quote.
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "520c82jer41cccy0v1yk0y2b4",
        name: "Data backup and recovery",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "This control objective focuses on the implementation of backup and recovery \
             procedures to ensure that data can be restored in the event of a data loss \
             incident. This includes regular backups, offsite storage, and testing of \
             backup and recovery procedures.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "6zexoeom75aipfqx1qfamrld7",
        name: "Encryption of data in transit and at rest",
        domain: Some(DATA_PROTECTION),
        description: None,
    },
    // The objectives the catalog publishes under the business continuity and recovery
    // domain: three whose published paragraph a recorded `ListObjectives` response quotes
    // in full.
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "9l3arklghxiyc6ehiknf70gti",
        name: "Business continuity",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: Some(
            "This control objective focuses on developing and maintaining plans, \
             procedures, and protocols that support an organization's ability to recover \
             critical business functions in the event of a disruption, including backup \
             and recovery and business impact analysis.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "8fub2rjbldjmrseky5zqny6b0",
        name: "Disaster recovery",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: Some(
            "This control objective focuses on the steps and technologies necessary to \
             recover critical information resources in the event of a natural disaster, \
             security event and/or incident, and/or system outage and ensure critical \
             business functions can continue.",
        ),
    },
    PublishedEntry {
        kind: OBJECTIVE,
        identifier: "3s5p8yvz8hb972himz4wdvag5",
        name: "Crisis and emergency management",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: Some(
            "This control objective focuses on the development and maintenance of plans \
             and procedures to mitigate the effects of and recover from a crisis or \
             emergency, and ensure that critical business functions can continue.",
        ),
    },
    // The common controls the catalog publishes under the three data-protection objectives
    // whose whole published set it records: the four of the data-classification objective,
    // the three of the data-integrity objective and the two of the retention and disposal
    // objective, each under the name the catalog publishes for its identifier and, where a
    // recorded listing response quotes it, that record's published paragraph.
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "32yq7wk3um50mmjw839j9hcbj",
        name: "Data classification",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Implement data classification mechanisms that categorize information based on \
             type, sensitivity, and value to the organization should it be modified, stolen, \
             or destroyed. Catalog the location of data to ensure protection mechanisms are \
             in place based on the classification of the data.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "6tf0qav5855yz3g2lqn9dajnp",
        name: "Monitoring for sensitive data",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Implement data loss prevention solutions to automatically monitor for and \
             remove or isolate sensitive data stored without authorization or transmitted \
             insecurely. This may include monitoring files, databases, hard disks, and other \
             storage as well as emails, web traffic, and communication channels.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "epec2gl08tc9h34eje10vywyo",
        name: "Control access to data",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Implement access control measures to limit access to and view of data to only \
             authorized individuals with a need to know anywhere data is stored or in \
             transmitted.",
        ),
    },
    // The fourth of that objective's set, under the name and the paragraph the catalog
    // publishes for its identifier.
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "k4b8tmnadiv915jzngfb56ck",
        name: "Data handling procedures",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Develop procedures for handling data securely throughout its lifecycle, \
             ensuring adherence to security policies based on classification and \
             acceptable usage. Include data management procedures for segregation, \
             protection, storage, transmission, availability, confidentiality, and \
             integrity.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "dvuethdn6sc68qllzn7bi1ngz",
        name: "Data error checking and correction",
        domain: Some(DATA_PROTECTION),
        description: Some("Detect and correct errors in data."),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "5yzdn1jhn60588yu7iqnu8x1r",
        name: "Data version control",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Maintain different versions of data to enable recovery and comparison of \
             previous state in case of data corruption or loss.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "dvee4q3r972gq3dj8tt4r4c42",
        name: "Data integrity and non-repudiation",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Generate unique identifiers for data to enable change and corruption \
             detection and provide authentication, non-repudiation, and integrity to \
             data. This includes the implementation and use of hashing, checksum \
             validation, and digital or electronic signatures.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "cka0tukunopu3vqts04wqfq2z",
        name: "Data retention and records management policies",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Define, document, and implement retention and records management policies \
             for different types of data based on classification to meet legal, \
             regulatory, and business requirements. This outlines the data retention \
             period, how and where data should be stored and archived, and requirements \
             for secure deletion and disposal.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "2x8lnap9dmj8q5mw1d7eig0d1",
        name: "Secure disposal of data",
        domain: Some(DATA_PROTECTION),
        description: Some(
            "Define, document, and implement procedures for secure deletion of data from \
             media, printed and digitally stored. This involves rendering the data \
             unreadable via wiping, clearing, degaussing, shredding, etc. Ensure data \
             disposal aligns with asset management and disposal procedures.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "1nxqoydhsjdyboc4frsrrmev",
        name: "Change request and approval",
        domain: Some(SECURE_DEVELOPMENT_LIFECYCLE),
        description: Some(
            "Define, document, implement, and maintain a formal process for submitting \
             and approving change requests. Change requests should outline the proposed \
             changes, their impact, and any associated risks. The requests should then be \
             reviewed and approved by the appropriate stakeholders, ensuring that changes \
             are properly assessed, authorized, and tracked.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "8xy67kb7kojr38ozqpmrm60d7",
        name: "Change deployment and automation",
        domain: Some(SECURE_DEVELOPMENT_LIFECYCLE),
        description: Some(
            "Implement an automated change deployment pipeline that automates deployment \
             of systems, software, and infrastructure as code (IaC) to production \
             environments through a controlled and consistent process. Enforce automated \
             security controls, perform validation checks, and provide a rollback \
             mechanism in case of deployment failures.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "2o50zyyv219ir9r7brjq0y37f",
        name: "Rollback and recovery procedures",
        domain: Some(SECURE_DEVELOPMENT_LIFECYCLE),
        description: Some(
            "Define, document, and implement procedures for rolling back changes and \
             patches that cause disruptions, system failures, adverse effects, or \
             compatibility issues. This includes maintaining backup copies of systems and \
             data prior to implementing changes, and ensuring the capability to restore \
             them in a timely manner. Test rollback procedures regularly and implement \
             recovery procedure to recover from data loss or service interruptions.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "bgzs5hpn3gsbmtvdzi7vuu7nb",
        name: "Change management processes",
        domain: Some(SECURE_DEVELOPMENT_LIFECYCLE),
        description: Some(
            "Document all changes made to systems or applications, including the nature \
             of the change, reason, the persons involved in requesting, implementing, \
             approving, and deploying the change, and the date and time of the change. \
             Changes should be tested upon deployment to verify no adverse impacts. A \
             change log should be readily accessible for review and audits. Implement \
             communication protocols to notify relevant stakeholders of upcoming changes, \
             their impact, and any required actions on their part. Update documentation \
             and implement applicable controls upon completion of significant changes.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "ez1ccu4xkxrmlekcvjqo3jk59",
        name: "Asset performance management",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Monitor and optimize the performance and security of assets, including \
             hardware and software.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "ez4hcdf2fpirhuyojurkval9w",
        name: "Asset maintenance scheduling",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Schedule and track maintenance activities for assets, including preventive \
             maintenance and repairs.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "7encqm6cfsw704eoahh3ujr7y",
        name: "Asset valuation",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Assign a value to assets based on their cost, replacement value, or other \
             relevant factors.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "5m9jk2j28m8m4nr53u4c3br0h",
        name: "Asset classification and categorization",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Classify or categorize assets, including systems, data, media, etc., into \
             different groups based on their characteristics, such as sensitivity and \
             criticality.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "3t7xstyxx02pdwx9qas1h0quh",
        name: "Asset sensitivity",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Define the sensitivity of assets, including their required level of \
             confidentiality, integrity, and availability.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "dlukqke1ha1ean2txc1juehes",
        name: "Asset criticality",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Define the criticality of assets, including their importance to business \
             operations and the potential impact of their loss or compromise.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "gr180qll01cux9k41amnf002",
        name: "Asset labeling",
        domain: Some(ASSET_MANAGEMENT),
        description: Some("Label assets with unique identifiers."),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "1ukpmkewk4i92tjmhsvewi4y7",
        name: "Inventory of authorized assets and automated discovery",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Maintain an asset inventory of organization authorized and existing \
             hardware, software, and media. Where possible, utilize automated tools to \
             facilitate the discovery and ongoing tracking of such assets.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "c0qrxhefhmxkbq22tiejp3enn",
        name: "Unauthorized asset management",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Take appropriate actions to identify and resolve unauthorized assets within \
             the network environment on a periodic and consistent basis. Appropriate \
             actions include, but are not limited to, removing the asset from the network, \
             quarantining the asset, or denying connectivity to the asset.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "d4s7ik8fgv8082v3x31hifzcc",
        name: "Asset inventory reconciliation and audit",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Reconcile the organization's asset inventory with other data sources, and \
             conduct asset audits to verify the accuracy of the asset inventory.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "5u2qgwuw3z1y0lrof60yf6264",
        name: "Asset tracking",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Track all physical and digital assets to ensure proper use and protection. \
             Monitor status of digital assets like systems, devices, software, \
             applications, and data throughout their lifecycle. Use real-time location \
             tracking for physical assets through technologies like GPS and RFID where \
             possible.",
        ),
    },
    // The library names this record by the identifier below and publishes the paragraph
    // recorded with it, under the name it publishes for that identifier.
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "1tejgq26c0djpzgskw31uscm4",
        name: "Asset inventory analysis and reporting",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Regularly analyze hardware and software assets to assess criticality, usage, \
             value, and other key metrics. Generate comprehensive reports on the asset \
             inventory.",
        ),
    },
    // The two further records the library publishes under the asset-inventory objective,
    // each with the name and paragraph it publishes for THAT identifier.
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "ec1fxlvgtcxlf2nzremqcca7r",
        name: "Asset status tracking",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Track and monitor asset status, including whether they are operational, in \
             maintenance, or out of service.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "eg1hxxu2e77a7w2wv79quwaxl",
        name: "Asset ownership",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Define asset owners, including who has responsibility for managing each \
             asset.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "aaaq1vhzpslfrk1o4hvgk3ti4",
        name: "Asset acquisition",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Assess potential security and compliance risks as part of the asset \
             acquisition process.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "eboqkjlzo44e0ia5wba1770tw",
        name: "Asset deployment",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Configure assets securely prior to deployment in the environment. Confirm \
             the proper integration of new assets with existing systems.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "76akwzuoa1j6cxqfsorr12e9k",
        name: "Secure asset management",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Implement asset management processes to securely track, control, and \
             document all organizational assets. Maintain configuration control of \
             systems undergoing service, repair, or pending return to service.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "bme9uq29isv0jdrdy4yj2c702",
        name: "Asset retirement and disposition",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Retire and dispose of assets, including media, that are no longer needed. \
             Securely erase or destroy any sensitive data before asset disposal.",
        ),
    },
    // The three common controls published under the asset loss objective: the catalog
    // names each of them by the identifier recorded here and publishes the name and
    // paragraph recorded beside it.
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "4kdrp1fqw2zy6shq95defui2y",
        name: "Asset loss prevention, recovery, and response",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Define and implement actions to prevent the accidental or malicious loss or \
             theft of assets their recovery. Include notification reporting to the \
             appropriate authorities and stakeholders.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "6rxe3eaojbhyha52wtvahsjxn",
        name: "Asset damage prevention and response",
        domain: Some(ASSET_MANAGEMENT),
        description: Some(
            "Define and implement procedures for preventing, managing, and mitigating \
             asset damage, including implementing asset protection mechanisms, assessing \
             the extent of any identified damage, and taking steps to repair or replace \
             the asset.",
        ),
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "6i6o73iaofk1dk6h4rgm6sccd",
        name: "Asset security incident response",
        domain: Some(ASSET_MANAGEMENT),
        // The publication's own paragraph, including the two full stops it ends with.
        description: Some(
            "Define and implement procedures for identifying, assessing, and responding \
             to asset-related security incidents..",
        ),
    },
    // The common controls the catalog publishes under the three objectives of the business
    // continuity and recovery domain, each under the name it publishes for that
    // identifier. A recorded `ListCommonControls` page names them without quoting their
    // paragraphs, so no paragraph is written here for them.
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "7s3t061xlrf2pg0ku4uc9ies2",
        name: "Emergency planning",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "v4vb6zir7567vnkcna9ioze",
        name: "Emergency communications systems",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "djyqf4shcydocdojrlplpu7jj",
        name: "Emergency training",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "44eolncpedpd3w78z60ick63v",
        name: "Disaster recovery and planning",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "23cq38u90eg87yoc8ctsc25qv",
        name: "High availability architecture",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "dchokxd0zjgz3nmih9mal12jw",
        name: "Fault tolerance and redundancy",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "3rcyajov1qp7dmyuxhty4la9z",
        name: "Business continuity and planning",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "4ac15bmhrj54hzbgrl8dq36go",
        name: "Business impact analysis",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
    PublishedEntry {
        kind: COMMON_CONTROL,
        identifier: "5nzyjix1vm9734750ghlfxew7",
        name: "Backup and recovery procedures",
        domain: Some(BUSINESS_CONTINUITY_AND_RECOVERY),
        description: None,
    },
];

/// One Security Hub-implemented control's published identity: `(designator, published
/// identifier)`.
///
/// Source: the Control Catalog's own published control list. The designator is the
/// control's `SH.` alias, which is "a human-readable designator, such as `SH.S3.1`"
/// (`smithy_query(query="shape", shape="ControlSummary")`).
const PUBLISHED_SECURITY_HUB_CONTROLS: &[(&str, &str)] = &[
    ("SH.CloudTrail.1", "435u8u4w5bsf02tkxga5jisbc"),
    ("SH.IAM.4", "ezfflnh8xgshxb78grtt5sjc5"),
    ("SH.IAM.5", "6g3gbim493yofkc9eg6vvnahm"),
];

/// The instant the catalog published the common-control library, in seconds since the
/// Unix epoch.
///
/// Source: the publication instant the catalog reports for the library's domains and
/// objectives. One instant, because the library is published as a whole.
const LIBRARY_PUBLICATION_TIME: f64 = 1_710_288_000.0;

/// The three listings that serve the library, and the member each carries its items in.
const LIBRARY_LISTINGS: [(&str, &str); 3] = [
    ("/domains", "Domains"),
    ("/objectives", "Objectives"),
    ("/common-controls", "CommonControls"),
];

/// The route and item member of the listing that serves entries of `kind`.
fn listing_for(kind: &str) -> (&'static str, &'static str) {
    match kind {
        DOMAIN => ("/domains", "Domains"),
        OBJECTIVE => ("/objectives", "Objectives"),
        COMMON_CONTROL => ("/common-controls", "CommonControls"),
        CONTROL => ("/list-controls", "Controls"),
        other => panic!("case {other}: the table only names kinds a listing serves"),
    }
}

/// Every entry a listing serves, keyed by its `Arn`, walked with `max_results` items per
/// page (`None` for the listing's own default page).
async fn listed_by_arn(
    emulator: &Emulator,
    path: &str,
    items_key: &str,
    max_results: Option<u32>,
) -> BTreeMap<String, Value> {
    let items = drain(emulator, path, items_key, max_results, "{}").await;
    assert!(
        !items.is_empty(),
        "case {path} maxResults={max_results:?}: the catalog must publish its {items_key}"
    );
    items
        .into_iter()
        .map(|item| {
            let arn = item["Arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {path}: an entry carries its ARN, got {item:?}"))
                .to_string();
            (arn, item)
        })
        .collect()
}

/// Every listing a recorded row names, each keyed by catalog kind and then by `Arn`, walked
/// with `max_results` items per page.
async fn taxonomy_listings(
    emulator: &Emulator,
    max_results: Option<u32>,
) -> BTreeMap<&'static str, BTreeMap<String, Value>> {
    let mut listings: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for kind in [DOMAIN, OBJECTIVE, COMMON_CONTROL] {
        let (path, items_key) = listing_for(kind);
        listings.insert(
            kind,
            listed_by_arn(emulator, path, items_key, max_results).await,
        );
    }
    listings
}

/// A timestamp member of a served entry, in seconds since the Unix epoch.
fn timestamp(case: &str, entry: &Value, member: &str) -> f64 {
    entry
        .get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case}: {member} must be a timestamp, got {entry:?}"))
}

/// Every recorded published entry — domain, objective or common control — is served under
/// the catalog's own ARN, with its published name, and an objective or a common control
/// reports its owning domain's published ARN.
#[tokio::test]
async fn every_published_library_entry_is_served_under_its_published_arn() {
    let emulator = Emulator::new();
    let listings = taxonomy_listings(&emulator, None).await;

    // The published ARN of each recorded domain, by the name it is published under, so an
    // objective's owning-domain reference can be checked against it.
    let domain_arns: BTreeMap<&str, String> = PUBLISHED_ENTRIES
        .iter()
        .filter(|row| row.kind == DOMAIN)
        .map(|row| (row.name, catalog_kind_arn(DOMAIN, row.identifier)))
        .collect();

    for row in PUBLISHED_ENTRIES {
        let arn = catalog_kind_arn(row.kind, row.identifier);
        let case = format!("{} {}", row.kind, row.identifier);
        let entry = listings[row.kind]
            .get(&arn)
            .unwrap_or_else(|| panic!("case {case}: the catalog must publish {arn}"));

        assert_eq!(
            entry["Name"].as_str(),
            Some(row.name),
            "case {case}: expected the published name {:?}, got {:?}",
            row.name,
            entry["Name"]
        );
        assert!(
            entry["Description"].as_str().is_some_and(|text| !text.is_empty()),
            "case {case}: a published entry carries its description, got {:?}",
            entry["Description"]
        );

        if let Some(domain_name) = row.domain {
            assert_eq!(
                at_path(entry, &["Domain", "Name"]),
                Some(domain_name),
                "case {case}: expected the owning domain {domain_name}, got {:?}",
                entry["Domain"]
            );
            // Where the owning domain's own published identity is recorded, the
            // back-reference must carry it: a client renders the taxonomy tree by
            // joining the two.
            if let Some(expected_domain_arn) = domain_arns.get(domain_name) {
                assert_eq!(
                    at_path(entry, &["Domain", "Arn"]),
                    Some(expected_domain_arn.as_str()),
                    "case {case}: expected the owning domain's published ARN \
                     {expected_domain_arn}, got {:?}",
                    entry["Domain"]
                );
                assert!(
                    listings[DOMAIN].contains_key(expected_domain_arn),
                    "case {case}: ListDomains must serve the domain {expected_domain_arn} \
                     this objective points at"
                );
            }
        }
    }
}

/// Every recorded published entry is enumerated by its listing, with the catalog's own
/// name and published paragraph, at every page size the listing is walked with.
///
/// The rows span every kind the library listings serve, objectives and common controls under
/// two different domains, and entries whose published paragraph this project records as well
/// as entries it does not (which still have to be served with a description of some kind).
/// The listing is walked both in its default page and one item per page: `control_catalog`'s
/// `every_list_operation_pages_its_whole_collection_exactly_once` already pins the item
/// set and order across page sizes, so what is added here is that the published WORDING
/// survives a resumed walk.
#[tokio::test]
async fn every_published_entry_is_served_with_the_catalogs_published_wording() {
    let emulator = Emulator::new();

    // The listing's own page, and a one-item-per-page walk: paging must not change WHICH
    // entries the catalog publishes, nor what it publishes about them.
    for page_size in [None, Some(1u32)] {
        let listings = taxonomy_listings(&emulator, page_size).await;

        for row in PUBLISHED_ENTRIES {
            let arn = catalog_kind_arn(row.kind, row.identifier);
            let case = format!("{} {} maxResults={page_size:?}", row.kind, row.identifier);
            let entry = listings[row.kind].get(&arn).unwrap_or_else(|| {
                panic!(
                    "case {case}: the catalog must enumerate {arn}, got {:?}",
                    listings[row.kind].keys()
                )
            });

            assert_eq!(
                entry["Name"].as_str(),
                Some(row.name),
                "case {case}: expected the published name {:?}, got {:?}",
                row.name,
                entry["Name"]
            );
            match row.description {
                Some(published) => assert_eq!(
                    entry["Description"].as_str(),
                    Some(published),
                    "case {case}: expected the catalog's published paragraph \
                     {published:?}, got {:?}",
                    entry["Description"]
                ),
                None => assert!(
                    entry["Description"]
                        .as_str()
                        .is_some_and(|text| !text.is_empty()),
                    "case {case}: a published entry carries a description, got {:?}",
                    entry["Description"]
                ),
            }
        }
    }
}

/// Every entry of the library — domains, objectives and common controls, not only the
/// recorded rows — carries the library's one publication instant, as `CreateTime` and,
/// unrevised, as `LastUpdateTime`.
#[tokio::test]
async fn every_library_entry_carries_the_librarys_publication_instant() {
    let emulator = Emulator::new();

    for (path, items_key) in LIBRARY_LISTINGS {
        let listed = listed_by_arn(&emulator, path, items_key, None).await;
        for (arn, entry) in &listed {
            let case = format!("{path} {arn}");
            assert_eq!(
                timestamp(&case, entry, "CreateTime"),
                LIBRARY_PUBLICATION_TIME,
                "case {case}: expected the library's publication instant \
                 {LIBRARY_PUBLICATION_TIME}, got {:?}",
                entry["CreateTime"]
            );
            assert_eq!(
                timestamp(&case, entry, "LastUpdateTime"),
                LIBRARY_PUBLICATION_TIME,
                "case {case}: an unrevised entry reports LastUpdateTime equal to its \
                 CreateTime, got {:?}",
                entry["LastUpdateTime"]
            );
        }
    }
}

/// A domain ARN harvested from `ListDomains` narrows `ListObjectives` to the objectives
/// published under that domain: the published identifier is usable as the filter key it
/// exists to be.
#[tokio::test]
async fn a_published_domain_arn_filters_the_objectives_under_it() {
    let emulator = Emulator::new();
    let domains = listed_by_arn(&emulator, "/domains", "Domains", None).await;

    for row in PUBLISHED_ENTRIES.iter().filter(|row| row.kind == DOMAIN) {
        let arn = catalog_kind_arn(DOMAIN, row.identifier);
        let case = format!("domain {}", row.identifier);
        assert!(
            domains.contains_key(&arn),
            "case {case}: ListDomains must publish {arn}"
        );

        let body = format!(r#"{{"ObjectiveFilter":{{"Domains":[{{"Arn":"{arn}"}}]}}}}"#);
        // Page size 1 as well, so the filtered walk is resumed across pages.
        for page_size in [None, Some(1u32)] {
            let filtered = drain(&emulator, "/objectives", "Objectives", page_size, &body).await;
            assert!(
                !filtered.is_empty(),
                "case {case} maxResults={page_size:?}: the domain's objectives must come \
                 back for the published ARN the client harvested"
            );
            for objective in &filtered {
                assert_eq!(
                    at_path(objective, &["Domain", "Arn"]),
                    Some(arn.as_str()),
                    "case {case} maxResults={page_size:?}: a filtered objective must \
                     belong to the domain filtered on, got {objective:?}"
                );
            }
        }
    }
}

/// Every row the taxonomy listings serve describes ITSELF: `ListDomains` and
/// `ListObjectives` carry one row per published entry, and no two rows of the taxonomy
/// share a `Name` or a `Description`.
///
/// The model documents `DomainSummary.Description` as "The description of the domain" and
/// `ObjectiveSummary.Description` as the description of that objective
/// (`smithy_query(query="shape", shape="DomainSummary,ObjectiveSummary")`), so a name and a
/// paragraph belong to the ONE entry the catalog publishes them for. A row that stands in
/// for another — a neighbouring entry's subject served under this ARN, or one paragraph
/// stretched over two rows — is what this test refuses, and it is the half of the rule the
/// recorded rows above cannot cover: the table here is generated from every row the two
/// listings return, so it spans the whole page a client reads rather than the entries whose
/// published text this project records.
#[tokio::test]
async fn every_taxonomy_row_carries_its_own_name_and_description() {
    let emulator = Emulator::new();

    // (the listing the row came from, its ARN, its Name, its Description).
    let mut rows: Vec<(&str, String, String, String)> = Vec::new();
    for (path, items_key) in [("/domains", "Domains"), ("/objectives", "Objectives")] {
        let listed = drain(&emulator, path, items_key, None, "{}").await;
        assert!(
            !listed.is_empty(),
            "case {path}: the catalog must publish its taxonomy, got an empty page"
        );
        for entry in &listed {
            let case = format!("{path} {entry:?}");
            let field = |member: &str| {
                at_path(entry, &[member])
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| panic!("case {case}: {member} is required on every row"))
                    .to_string()
            };
            rows.push((path, field("Arn"), field("Name"), field("Description")));
        }
    }

    // Within one listing a name identifies the entry; across the taxonomy a paragraph
    // does, because it is written about that entry.
    let mut by_name: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
    let mut by_description: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, arn, name, description) in &rows {
        by_name
            .entry((path, name.as_str()))
            .or_default()
            .push(arn.as_str());
        by_description
            .entry(description.as_str())
            .or_default()
            .push(arn.as_str());
    }

    for ((path, name), arns) in &by_name {
        assert_eq!(
            arns.len(),
            1,
            "case {path} {name:?}: one published entry carries this name, got {arns:?}"
        );
    }
    for (description, arns) in &by_description {
        assert_eq!(
            arns.len(),
            1,
            "case {description:?}: a published paragraph describes the one entry it is \
             published for, got {arns:?}"
        );
    }
}

/// Every Security Hub control the catalog records a published identity for is served
/// under its published control ARN, and the controls the catalog released as one carry
/// one `CreateTime`.
#[tokio::test]
async fn published_security_hub_controls_carry_their_published_identity() {
    let emulator = Emulator::new();
    let controls = drain(&emulator, "/list-controls", "Controls", None, "{}").await;
    assert!(
        !controls.is_empty(),
        "case catalog: ListControls must publish the catalog's controls"
    );

    let mut release_instants: BTreeSet<i64> = BTreeSet::new();
    for (designator, identifier) in PUBLISHED_SECURITY_HUB_CONTROLS {
        let case = *designator;
        let expected_arn = catalog_arn(identifier);
        let summary = controls
            .iter()
            .find(|control| {
                control["Aliases"]
                    .as_array()
                    .is_some_and(|aliases| aliases.iter().any(|alias| alias == designator))
            })
            .unwrap_or_else(|| panic!("case {case}: the catalog must publish this control"));

        assert_eq!(
            summary["Arn"].as_str(),
            Some(expected_arn.as_str()),
            "case {case}: expected the catalog's published ARN {expected_arn}, got {:?}",
            summary["Arn"]
        );
        // The control reads back by the ARN a client harvested from the listing.
        let read_back = emulator
            .ok(
                "/get-control",
                &format!(r#"{{"ControlArn":"{expected_arn}"}}"#),
            )
            .await;
        assert_eq!(
            read_back["Arn"].as_str(),
            Some(expected_arn.as_str()),
            "case {case}: GetControl must resolve the published ARN, got {read_back:?}"
        );
        release_instants.insert(timestamp(case, summary, "CreateTime") as i64);
    }

    assert_eq!(
        release_instants.len(),
        1,
        "case Security Hub controls: controls the catalog released together must share \
         one CreateTime, got {release_instants:?}"
    );
}

/// One entry outside the taxonomy listings whose published DESCRIPTION the catalog
/// records: a common control, or a control.
///
/// Source: the Control Catalog's own published records — the opaque identifier its ARN
/// carries, and the text it publishes as the entry's description (for a Security
/// Hub-implemented control, the sentence the catalog publishes for that control; for a
/// common control, the paragraph the common-control library publishes under its
/// objective). The rows span what the rule generalises over: both kinds, descriptions of
/// one sentence and of several, the two implementing surfaces a control is published
/// over, and four different owning objectives — and most of them are entries no step this
/// suite was written for named, so the rule is asserted beyond the cited ones.
struct PublishedDescription {
    kind: &'static str,
    identifier: &'static str,
    description: &'static str,
}

/// Common controls and controls whose published description the catalog records.
const PUBLISHED_DESCRIPTIONS: &[PublishedDescription] = &[
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "1ukpmkewk4i92tjmhsvewi4y7",
        description: "Maintain an asset inventory of organization authorized and \
                      existing hardware, software, and media. Where possible, utilize \
                      automated tools to facilitate the discovery and ongoing tracking \
                      of such assets.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "7encqm6cfsw704eoahh3ujr7y",
        description: "Assign a value to assets based on their cost, replacement value, \
                      or other relevant factors.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "ez1ccu4xkxrmlekcvjqo3jk59",
        description: "Monitor and optimize the performance and security of assets, \
                      including hardware and software.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "ez4hcdf2fpirhuyojurkval9w",
        description: "Schedule and track maintenance activities for assets, including \
                      preventive maintenance and repairs.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "aaaq1vhzpslfrk1o4hvgk3ti4",
        description: "Assess potential security and compliance risks as part of the \
                      asset acquisition process.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "eboqkjlzo44e0ia5wba1770tw",
        description: "Configure assets securely prior to deployment in the environment. \
                      Confirm the proper integration of new assets with existing systems.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "bme9uq29isv0jdrdy4yj2c702",
        description: "Retire and dispose of assets, including media, that are no longer \
                      needed. Securely erase or destroy any sensitive data before asset \
                      disposal.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "1nxqoydhsjdyboc4frsrrmev",
        description: "Define, document, implement, and maintain a formal process for \
                      submitting and approving change requests. Change requests should \
                      outline the proposed changes, their impact, and any associated \
                      risks. The requests should then be reviewed and approved by the \
                      appropriate stakeholders, ensuring that changes are properly \
                      assessed, authorized, and tracked.",
    },
    PublishedDescription {
        kind: COMMON_CONTROL,
        identifier: "8xy67kb7kojr38ozqpmrm60d7",
        description: "Implement an automated change deployment pipeline that automates \
                      deployment of systems, software, and infrastructure as code (IaC) \
                      to production environments through a controlled and consistent \
                      process. Enforce automated security controls, perform validation \
                      checks, and provide a rollback mechanism in case of deployment \
                      failures.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "ezfflnh8xgshxb78grtt5sjc5",
        description: "This AWS control checks whether the root user access key is \
                      available.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "6g3gbim493yofkc9eg6vvnahm",
        description: "This AWS control checks whether AWS Multi-Factor Authentication \
                      (MFA) is enabled for all AWS Identity and Access Management (IAM) \
                      users that use a console password.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "435u8u4w5bsf02tkxga5jisbc",
        description: "This AWS control checks that there is at least one multi-region \
                      AWS CloudTrail trail includes read and write management events.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "624yg0j9d8swiglwfc1m4kvnm",
        description: "This AWS control checks whether CloudTrail log file validation is \
                      enabled.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "62smpoz33dsy0oa7u1iwa58lz",
        description: "This AWS control checks whether Amazon GuardDuty is enabled in \
                      your AWS account and region.",
    },
    // Controls the catalog publishes over AWS Config managed rules carry the implementing
    // rule's own published description — the published name followed by the rule's
    // compliance criterion — while the one Control Tower publishes carries Control
    // Tower's own description of the governance it provides.
    PublishedDescription {
        kind: CONTROL,
        identifier: "busl8v9ammpova2fu55ho38xr",
        description: "Checks if Amazon OpenSearch Service domains are configured to send \
                      logs to Amazon CloudWatch Logs. This rule is NON_COMPLIANT if \
                      logging is not configured.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "do409wxz0xclk1rdfnmfnvshi",
        description: "Checks if enhanced monitoring is enabled for Amazon RDS instances. \
                      The rule is NON_COMPLIANT if 'monitoringInterval' is '0' in the \
                      configuration item of the RDS instance or if 'monitoringInterval' \
                      does not match the rule parameter value.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "7a1sn8cow33mgz8w5pp5hoyqr",
        description: "Checks if Amazon Redshift clusters are encrypted. The rule is \
                      NON_COMPLIANT if an Amazon Redshift cluster is not encrypted or is \
                      encrypted with a key other than the one provided in the kmsKeyArn \
                      parameter.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "24izmu4k16gv9tvd7sexnyrfy",
        description: "Reduce vulnerability from weak authentication by using Multi-Factor \
                      Authentication (MFA), which adds an extra authentication code on \
                      top of a user name and password.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "2i4ram4ies12xq8qqfu4sj959",
        description: "Checks if S3 buckets are publicly accessible. The rule is \
                      NON_COMPLIANT if an S3 bucket is not listed in the \
                      excludedPublicBuckets parameter and bucket level settings are \
                      public.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "733aqnvt31s52f1avti1exmx2",
        description: "Checks if the S3 buckets are encrypted with AWS Key Management \
                      Service (AWS KMS). The rule is NON_COMPLIANT if the Amazon S3 \
                      bucket is not encrypted with an AWS KMS key.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "3b7ib9mi87kcw90atgx2nboax",
        description: "Checks if an AWS Key Management Service (AWS KMS) key is configured \
                      for an Amazon SageMaker notebook instance. The rule is \
                      NON_COMPLIANT if 'KmsKeyId' is not specified for the Amazon \
                      SageMaker notebook instance.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "csnvrw7mgr6rhsxaubf2tjvor",
        description: "Checks if security groups allowing unrestricted incoming traffic \
                      ('0.0.0.0/0' or '::/0') only allow inbound TCP or UDP connections \
                      on authorized ports. The rule is NON_COMPLIANT if such security \
                      groups do not have ports specified in the rule parameters.",
    },
    PublishedDescription {
        kind: CONTROL,
        identifier: "e2295tj5r7h3b8s220ma33bxd",
        description: "Checks if logging is enabled on AWS WAFv2 regional and global web \
                      access control lists (web ACLs). The rule is NON_COMPLIANT if the \
                      logging is enabled but the logging destination does not match the \
                      value of the parameter.",
    },
];

/// Page sizes the listings below are walked with: the listing's own default page, and a
/// size that splits every one of them across several pages, so a resumed walk has to
/// carry the published wording too.
const WORDING_PAGE_SIZES: [Option<u32>; 2] = [None, Some(7)];

/// Every entry whose published description the catalog records, as
/// `(kind, identifier, published description)` — the taxonomy rows above whose paragraph
/// is recorded, plus the common controls and controls of [`PUBLISHED_DESCRIPTIONS`].
fn recorded_descriptions() -> Vec<(&'static str, &'static str, &'static str)> {
    PUBLISHED_ENTRIES
        .iter()
        .filter_map(|row| {
            row.description
                .map(|description| (row.kind, row.identifier, description))
        })
        .chain(
            PUBLISHED_DESCRIPTIONS
                .iter()
                .map(|row| (row.kind, row.identifier, row.description)),
        )
        .collect()
}

/// Every entry whose published description the catalog records is served with THAT text,
/// character for character, by the listing that publishes it — at the listing's own page
/// size and at one that splits it across pages.
///
/// The rows span all four kinds the catalog publishes (domain, objective, common control
/// and control), descriptions of one sentence and of several, and both surfaces a control
/// is implemented over. A description the emulator composes from the entry's subject —
/// shorter, re-worded, or naming the implementing rule — fails this test, which is the
/// point of it: the catalog is a publication, and its text is published content rather
/// than something to be summarised.
#[tokio::test]
async fn every_recorded_entry_is_served_with_the_catalogs_published_description() {
    let emulator = Emulator::new();
    let rows = recorded_descriptions();
    assert!(
        rows.len() > 10,
        "case table: the published-wording rows must span the catalog, got {}",
        rows.len()
    );

    for page_size in WORDING_PAGE_SIZES {
        let mut listings: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
        for (kind, _, _) in &rows {
            if !listings.contains_key(kind) {
                let (path, items_key) = listing_for(kind);
                listings.insert(
                    kind,
                    listed_by_arn(&emulator, path, items_key, page_size).await,
                );
            }
        }

        for (kind, identifier, published) in &rows {
            let arn = catalog_kind_arn(kind, identifier);
            let case = format!("{kind} {identifier} maxResults={page_size:?}");
            let entry = listings[kind]
                .get(&arn)
                .unwrap_or_else(|| panic!("case {case}: the catalog must publish {arn}"));
            assert_eq!(
                entry["Description"].as_str(),
                Some(*published),
                "case {case}: expected the catalog's published description \
                 {published:?}, got {:?}",
                entry["Description"]
            );
        }
    }
}

/// One published description per entry, wherever the catalog reports it: an objective and
/// a common control carry the same text in the listing narrowed to their parent as in the
/// unfiltered one, and a control carries the same text in `GetControl` as in
/// `ListControls`.
///
/// The rows are the same table as above, so this adds the agreement BETWEEN the readers of
/// one entry: a client that re-reads a catalog entry through the filter it harvested the
/// parent ARN from, or through the ARN itself, must not be handed a second wording.
#[tokio::test]
async fn a_published_description_is_one_text_wherever_the_catalog_reports_it() {
    let emulator = Emulator::new();
    let mut compared_kinds: BTreeSet<&str> = BTreeSet::new();

    for (kind, identifier, published) in recorded_descriptions() {
        let arn = catalog_kind_arn(kind, identifier);
        let case = format!("{kind} {identifier}");
        let (path, items_key) = listing_for(kind);
        let listed = listed_by_arn(&emulator, path, items_key, None).await;
        let entry = listed
            .get(&arn)
            .unwrap_or_else(|| panic!("case {case}: the catalog must publish {arn}"));

        // The second reader of this entry: the filter that narrows to its parent, or —
        // for a control — the read that resolves its ARN.
        let second = match kind {
            CONTROL => emulator
                .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
                .await,
            OBJECTIVE => {
                let domain_arn = at_path(entry, &["Domain", "Arn"])
                    .unwrap_or_else(|| panic!("case {case}: an objective reports its domain"));
                let body =
                    format!(r#"{{"ObjectiveFilter":{{"Domains":[{{"Arn":"{domain_arn}"}}]}}}}"#);
                one_of(&emulator, path, items_key, &body, &arn, &case).await
            }
            COMMON_CONTROL => {
                let objective_arn = at_path(entry, &["Objective", "Arn"]).unwrap_or_else(|| {
                    panic!("case {case}: a common control reports its objective")
                });
                let body = format!(
                    r#"{{"CommonControlFilter":{{"Objectives":[{{"Arn":"{objective_arn}"}}]}}}}"#
                );
                one_of(&emulator, path, items_key, &body, &arn, &case).await
            }
            // A domain is served by one reader only, so there is no second wording of it
            // to disagree with; the listing itself is covered by the test above.
            _ => continue,
        };

        assert_eq!(
            second["Description"].as_str(),
            Some(published),
            "case {case}: the second reader of the entry must report the published \
             description {published:?}, got {:?}",
            second["Description"]
        );
        assert_eq!(
            second["Description"], entry["Description"],
            "case {case}: two readers of one entry must report one description, got {:?} \
             and {:?}",
            second["Description"], entry["Description"]
        );
        compared_kinds.insert(kind);
    }

    for kind in [OBJECTIVE, COMMON_CONTROL, CONTROL] {
        assert!(
            compared_kinds.contains(kind),
            "case table: the rows must reach a {kind} with two readers, saw \
             {compared_kinds:?}"
        );
    }
}

/// A published name or paragraph is served under the ONE ARN the catalog publishes it
/// under, and that ARN is served with it: the text and the identifier belong together.
///
/// The rule the two tests above assert per entry has a second half this one covers: a
/// catalog entry is identified by its ARN, so the published text of one entry must not
/// appear under the ARN of another — the failure mode where a published identifier is
/// served with a neighbouring entry's subject, which a client that resolves an ARN to a
/// name reads as a different control than the one it asked about. Each recorded row is
/// checked in both directions: the ARN carries the recorded text, and no other entry of
/// that kind carries it.
///
/// The rows are the same tables as above, so they span every kind the catalog publishes,
/// paragraphs of one sentence and of several, and entries under four owning objectives and
/// several domains.
#[tokio::test]
async fn published_text_and_the_arn_that_publishes_it_are_served_together() {
    let emulator = Emulator::new();
    let descriptions = recorded_descriptions();
    let mut listings: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for kind in descriptions
        .iter()
        .map(|(kind, _, _)| *kind)
        .chain(PUBLISHED_ENTRIES.iter().map(|row| row.kind))
    {
        if !listings.contains_key(kind) {
            let (path, items_key) = listing_for(kind);
            listings.insert(
                kind,
                listed_by_arn(&emulator, path, items_key, None).await,
            );
        }
    }

    // Every recorded paragraph: served under its own ARN, and under no other.
    for (kind, identifier, published) in &descriptions {
        let arn = catalog_kind_arn(kind, identifier);
        let case = format!("{kind} {identifier}");
        let carriers = arns_carrying(&listings[kind], "Description", published);
        assert_eq!(
            carriers,
            vec![arn.clone()],
            "case {case}: the published paragraph {published:?} must be served under \
             {arn} and under no other ARN, got {carriers:?}"
        );
    }

    // Every recorded name: the same, over the kind's listing.
    for row in PUBLISHED_ENTRIES {
        let arn = catalog_kind_arn(row.kind, row.identifier);
        let case = format!("{} {}", row.kind, row.identifier);
        let carriers = arns_carrying(&listings[row.kind], "Name", row.name);
        assert_eq!(
            carriers,
            vec![arn.clone()],
            "case {case}: the published name {:?} must be served under {arn} and under no \
             other ARN, got {carriers:?}",
            row.name
        );
    }
}

/// The ARNs of the entries in `listing` whose `member` is exactly `text`.
fn arns_carrying(listing: &BTreeMap<String, Value>, member: &str, text: &str) -> Vec<String> {
    listing
        .iter()
        .filter(|(_, entry)| entry[member].as_str() == Some(text))
        .map(|(arn, _)| arn.clone())
        .collect()
}

/// The one entry `arn` names in the listing at `path` narrowed by `body`, or a panic
/// naming the case.
async fn one_of(
    emulator: &Emulator,
    path: &str,
    items_key: &str,
    body: &str,
    arn: &str,
    case: &str,
) -> Value {
    let items = drain(emulator, path, items_key, None, body).await;
    items
        .into_iter()
        .find(|item| at_path(item, &["Arn"]) == Some(arn))
        .unwrap_or_else(|| panic!("case {case}: the filtered listing must serve {arn}"))
}

/// One published parent-to-child link of the library: the published identifier of a
/// domain, of an objective the catalog publishes under it, and of the common controls it
/// publishes under that objective.
///
/// Source: the Control Catalog's own published ontology — the same identifiers
/// `src/state/published_ontology.rs` records, whose header carries their provenance.
/// `common_controls` lists the entries the catalog publishes under the objective, and is
/// empty for an objective whose published common-control identifiers this project does not
/// record (the walk still has to reach that objective from its domain).
struct PublishedParentage {
    domain: &'static str,
    objective: &'static str,
    common_controls: &'static [&'static str],
}

/// Published links a client walks downward, spanning four domains, objectives with and
/// without a recorded common-control set, and child counts from none recorded to four.
const PUBLISHED_PARENTAGE: &[PublishedParentage] = &[
    PublishedParentage {
        domain: "d4msesd9vvmzmmuvlv06m92uq",
        objective: "ad11p1961s8erra9m185wa1nn",
        common_controls: &["1ukpmkewk4i92tjmhsvewi4y7", "5u2qgwuw3z1y0lrof60yf6264"],
    },
    PublishedParentage {
        domain: "d4msesd9vvmzmmuvlv06m92uq",
        objective: "5ve4jodybrg8wnky75fp50sbf",
        common_controls: &["aaaq1vhzpslfrk1o4hvgk3ti4", "bme9uq29isv0jdrdy4yj2c702"],
    },
    PublishedParentage {
        domain: "33mjpzadrlwo1by3c1012ai5i",
        objective: "9l3arklghxiyc6ehiknf70gti",
        common_controls: &[],
    },
    PublishedParentage {
        domain: "eyrstdrz8kmo28x5j8vgal6au",
        objective: "14qj3s9axkdma059lhktc14dx",
        common_controls: &["1nxqoydhsjdyboc4frsrrmev", "bgzs5hpn3gsbmtvdzi7vuu7nb"],
    },
    // The data protection domain and the three objectives the catalog publishes under it,
    // one of them with the four common controls published under that objective.
    PublishedParentage {
        domain: "884eyhr622uy73h6i1mjb9lfb",
        objective: "ckq1iu6726fp2eyp3zhbctae4",
        common_controls: &[
            "32yq7wk3um50mmjw839j9hcbj",
            "6tf0qav5855yz3g2lqn9dajnp",
            "epec2gl08tc9h34eje10vywyo",
            "k4b8tmnadiv915jzngfb56ck",
        ],
    },
    PublishedParentage {
        domain: "884eyhr622uy73h6i1mjb9lfb",
        objective: "b25jm3r1yz5pci8y4xkc95aeu",
        common_controls: &[],
    },
    PublishedParentage {
        domain: "884eyhr622uy73h6i1mjb9lfb",
        objective: "dn3wq6cvz5qfa1wjmjmtq6daq",
        common_controls: &[],
    },
    // The objective the catalog publishes for encryption of data in transit and at rest,
    // and the one it publishes for backup and recovery: both of the data protection
    // domain, neither with a recorded common-control set.
    PublishedParentage {
        domain: "884eyhr622uy73h6i1mjb9lfb",
        objective: "6zexoeom75aipfqx1qfamrld7",
        common_controls: &[],
    },
    PublishedParentage {
        domain: "884eyhr622uy73h6i1mjb9lfb",
        objective: "520c82jer41cccy0v1yk0y2b4",
        common_controls: &[],
    },
];

/// A published ARN walks DOWN the library: a domain ARN harvested from `ListDomains`
/// narrows `ListObjectives` to a page that carries the objectives the catalog publishes
/// under it, and each of those objective ARNs narrows `ListCommonControls` to a page that
/// carries the common controls published under it — every child reporting the published
/// ARNs of the parents the client walked through.
///
/// This is the join the published identifiers exist for, and the half of the rule a
/// per-entry assertion cannot cover: an entry served under an identifier of the emulator's
/// own making is absent from the page the client reaches with the published one, however
/// well-formed its row is. Walked at the listing's own page size and one item per page, so
/// a resumed filtered walk carries the same parentage.
#[tokio::test]
async fn a_published_arn_walks_down_to_the_children_published_under_it() {
    let emulator = Emulator::new();

    for page_size in [None, Some(1u32)] {
        for row in PUBLISHED_PARENTAGE {
            let domain_arn = catalog_kind_arn(DOMAIN, row.domain);
            let objective_arn = catalog_kind_arn(OBJECTIVE, row.objective);
            let case = format!(
                "domain {} -> objective {} maxResults={page_size:?}",
                row.domain, row.objective
            );

            let body = format!(r#"{{"ObjectiveFilter":{{"Domains":[{{"Arn":"{domain_arn}"}}]}}}}"#);
            let objectives = drain(&emulator, "/objectives", "Objectives", page_size, &body).await;
            let objective = objectives
                .iter()
                .find(|item| at_path(item, &["Arn"]) == Some(objective_arn.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "case {case}: the domain's page must carry {objective_arn}, got {:?}",
                        objectives
                            .iter()
                            .filter_map(|item| at_path(item, &["Arn"]))
                            .collect::<Vec<_>>()
                    )
                });
            assert_eq!(
                at_path(objective, &["Domain", "Arn"]),
                Some(domain_arn.as_str()),
                "case {case}: the objective must report the domain walked through, got {:?}",
                objective["Domain"]
            );

            let body = format!(
                r#"{{"CommonControlFilter":{{"Objectives":[{{"Arn":"{objective_arn}"}}]}}}}"#
            );
            let common_controls =
                drain(&emulator, "/common-controls", "CommonControls", page_size, &body).await;
            assert!(
                !common_controls.is_empty(),
                "case {case}: a published objective carries the common controls that meet it"
            );
            for identifier in row.common_controls {
                let arn = catalog_kind_arn(COMMON_CONTROL, identifier);
                let common_control = common_controls
                    .iter()
                    .find(|item| at_path(item, &["Arn"]) == Some(arn.as_str()))
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case}: the objective's page must carry {arn}, got {:?}",
                            common_controls
                                .iter()
                                .filter_map(|item| at_path(item, &["Arn"]))
                                .collect::<Vec<_>>()
                        )
                    });
                assert_eq!(
                    at_path(common_control, &["Objective", "Arn"]),
                    Some(objective_arn.as_str()),
                    "case {case} {identifier}: the common control must report the objective \
                     walked through, got {:?}",
                    common_control["Objective"]
                );
                assert_eq!(
                    at_path(common_control, &["Domain", "Arn"]),
                    Some(domain_arn.as_str()),
                    "case {case} {identifier}: the common control must report the domain \
                     walked through, got {:?}",
                    common_control["Domain"]
                );
            }
        }
    }
}
