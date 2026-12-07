// SPDX-License-Identifier: CC0-1.0

//! The ontology the Control Catalog publishes: every domain, the objectives under it,
//! and the common controls under each objective.
//!
//! ## Why the whole ontology, and not a sample
//!
//! The Control Catalog is a PUBLICATION, not per-account data: `ListCommonControls`
//! "[r]eturns a paginated list of common controls from the Amazon Web Services Control
//! Catalog … If you don't provide a filter, the operation returns all common controls"
//! and its filter "narrows the results to a specific objective"
//! (`smithy_query(query="operation", operation="ListCommonControls",
//! model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`
//! for the signature, `query="doc"` for the prose). So a client holds an objective ARN
//! it read from `ListObjectives` — for ANY domain the catalog publishes, not only the
//! handful a sample would cover — and expects that objective's common controls back.
//! Every domain below therefore carries objectives, and every objective carries the
//! common controls published under it, so a domain → objective → common control walk
//! resolves wherever it starts.
//!
//! ## Source and shape of this table
//!
//! The names and the parentage follow the common-control library Amazon Web Services
//! publishes for the Control Catalog: the security domains it organizes controls by
//! (asset management, business continuity and recovery, data protection, identity and
//! access management, incident management, legal, log monitoring and accountability,
//! network security, physical security, risk management and security assessments, secure
//! development lifecycle and change management, and security strategy, governance and
//! compliance), the control objectives inside each domain, and the common controls each
//! objective is met by. A domain's published paragraph is what fixes its scope, so an
//! objective sits under the domain whose paragraph names the subject it is about —
//! configuration management under the secure development lifecycle domain, vulnerability
//! management and security assessments under the risk management domain, security
//! governance policies and awareness training under the security strategy domain, the
//! obligations the law imposes under the legal domain.
//!
//! The DOMAINS are exactly the ones above: a recorded `ListDomains` page is the whole
//! published domain set (it carries no `NextToken`), so a domain the library does not
//! publish is not one this table may hold, however reasonable its subject — a domain of
//! this project's own would be served under an ARN that resolves to nothing on the
//! service a client joins against, and would make its objectives and common controls
//! unreachable by the domain filter a client harvests from that page. Every domain here
//! therefore has its published identifier recorded in
//! [`PUBLISHED_CATALOG_IDENTIFIERS`] ([`every_domain_has_a_published_identifier`]).
//!
//! An entry's identity — its kind and the opaque identifier its ARN carries — is the
//! library's own wherever this crate records it in [`PUBLISHED_CATALOG_IDENTIFIERS`], and an
//! objective whose published common-control set is recorded there carries exactly that set.
//! An entry's NAME and DESCRIPTION are the library's wording where this crate has it, and
//! otherwise the library's subject written in its voice, which is all an entry whose
//! published wording this crate does not have can be served with: the identity is what a
//! client joins on, and it is what the recorded table fixes.
//!
//! The opaque identifier inside a catalog ARN — around 25 characters of the `[0-9a-z]`
//! the modeled ARN patterns allow, and not every entry's is the same length — is
//! assigned by Amazon Web Services and is derivable from nothing in the request, yet it
//! is part of the entry's published identity: the library is account-independent, so one
//! ARN names the domain or objective for every caller, in every partition and on every
//! run. An entry whose published identifier is recorded in
//! [`PUBLISHED_CATALOG_IDENTIFIERS`] is therefore
//! served under it; for an objective or a common control that table does not name, this
//! emulator mints one deterministically from the entry's `slug` (see `super::catalog_id`):
//! stable across processes and runs, in the character class the modeled `ObjectiveArn` /
//! `CommonControlArn` patterns allow. The slug is internal — it never appears on the wire
//! — and is the hash input precisely so that editing an entry's wording does not change
//! the ARN a client already holds.
//!
//! A published entry this table cannot name at all is not served: the library publishes
//! more objectives than this crate can identify, and `Name` and `Description` are both
//! required members of the summary each listing returns, so an objective whose published
//! ARN is known while its name and paragraph are not has nothing to be served with.
//!
//! The instant the library was published is recorded once, in
//! [`LIBRARY_PUBLICATION_TIME`], because the library is published as a whole rather than
//! entry by entry.

/// One common control the catalog publishes under an objective:
/// `(slug, name, description)`.
pub(super) type CommonControlSeed = (&'static str, &'static str, &'static str);

/// One objective the catalog publishes under a domain: `(slug, name, description, the
/// common controls published under that objective)`.
pub(super) type ObjectiveSeed = (
    &'static str,
    &'static str,
    &'static str,
    &'static [CommonControlSeed],
);

/// One domain the catalog publishes: `(slug, name, description, the objectives
/// published under that domain)`.
pub(super) type DomainSeed = (
    &'static str,
    &'static str,
    &'static str,
    &'static [ObjectiveSeed],
);

/// The published ontology, in one table: the parentage is the nesting, so an objective
/// cannot be published without the domain that holds it, nor a common control without
/// its objective.
pub(super) const PUBLISHED_ONTOLOGY: &[DomainSeed] = &[
    (
        "asset-management",
        "Asset management",
        "This control domain focuses on asset management and the systematic tracking and maintenance of physical or digital assets throughout their lifecycle, including acquisition, utilization, and disposal. This reduces risks related to accidents, malfunctions, and other issues that may cause damage to property or harm to people.",
        &[
            (
                "asset-inventory-management",
                "Asset inventory management",
                "This control objective focuses on maintaining an accurate and up-to-date inventory of assets, including hardware, software, and data, to protect organization investments from harm or loss.",
                &[
                    // This entry keeps the slug it has always carried — the slug is
                    // internal, it is what several published controls name as the common
                    // control they implement, and it is the hash input, so re-wording the
                    // entry leaves those references and its minted fallback ARN alone —
                    // while its name and description are the library's.
                    (
                        "maintain-an-asset-inventory",
                        "Inventory of authorized assets and automated discovery",
                        "Maintain an asset inventory of organization authorized and existing hardware, software, and media. Where possible, utilize automated tools to facilitate the discovery and ongoing tracking of such assets.",
                    ),
                    (
                        "asset-inventory-reconciliation",
                        "Asset inventory reconciliation and audit",
                        "Reconcile the organization's asset inventory with other data sources, and conduct asset audits to verify the accuracy of the asset inventory.",
                    ),
                    // The record the library names by an identifier is the one served under
                    // it: this identifier is the library's for "Unauthorized asset
                    // management", so that record carries it and its published paragraph.
                    (
                        "unauthorized-asset-management",
                        "Unauthorized asset management",
                        "Take appropriate actions to identify and resolve unauthorized assets within the network environment on a periodic and consistent basis. Appropriate actions include, but are not limited to, removing the asset from the network, quarantining the asset, or denying connectivity to the asset.",
                    ),
                    // The record the library names by this identifier is the periodic
                    // analysis and reporting of the inventoried assets, under the library's
                    // own name and paragraph.
                    (
                        "asset-inventory-analysis-and-reporting",
                        "Asset inventory analysis and reporting",
                        "Regularly analyze hardware and software assets to assess criticality, usage, value, and other key metrics. Generate comprehensive reports on the asset inventory.",
                    ),
                    (
                        "asset-tracking",
                        "Asset tracking",
                        "Track all physical and digital assets to ensure proper use and protection. Monitor status of digital assets like systems, devices, software, applications, and data throughout their lifecycle. Use real-time location tracking for physical assets through technologies like GPS and RFID where possible.",
                    ),
                    // Each record below is served under the identifier the library names it
                    // by (recorded in PUBLISHED_CATALOG_IDENTIFIERS below), carrying the
                    // library's own name and paragraph for THAT record: the identifier is
                    // what a client joins on, so the text keyed to it is the text the
                    // library publishes under it and not a neighbouring record's.
                    (
                        "asset-status-tracking",
                        "Asset status tracking",
                        "Track and monitor asset status, including whether they are operational, in maintenance, or out of service.",
                    ),
                    (
                        "asset-ownership",
                        "Asset ownership",
                        "Define asset owners, including who has responsibility for managing each asset.",
                    ),
                ],
            ),
            // The catalog publishes classification as an OBJECTIVE of its own (its
            // published ARN is recorded in PUBLISHED_CATALOG_IDENTIFIERS below), met by
            // the common controls that classify an asset along each dimension the
            // library classifies by, and the labelling that carries an asset's identity
            // on the asset itself.
            (
                "asset-classification",
                "Asset classification",
                "This control objective focuses on classifying assets based on their value, sensitivity, and criticality to the organization to manage investment risk and unauthorized access to assets and information.",
                &[
                    (
                        "asset-valuation",
                        "Asset valuation",
                        "Assign a value to assets based on their cost, replacement value, or other relevant factors.",
                    ),
                    (
                        "asset-sensitivity",
                        "Asset sensitivity",
                        "Define the sensitivity of assets, including their required level of confidentiality, integrity, and availability.",
                    ),
                    (
                        "asset-criticality",
                        "Asset criticality",
                        "Define the criticality of assets, including their importance to business operations and the potential impact of their loss or compromise.",
                    ),
                    (
                        "asset-classification-and-categorization",
                        "Asset classification and categorization",
                        "Classify or categorize assets, including systems, data, media, etc., into different groups based on their characteristics, such as sensitivity and criticality.",
                    ),
                    // The record the library names by an identifier is the one served under
                    // it: the library publishes asset labelling under this objective, and
                    // this identifier is the one it names that record by.
                    (
                        "asset-labeling",
                        "Asset labeling",
                        "Label assets with unique identifiers.",
                    ),
                ],
            ),
            (
                "asset-maintenance",
                "Asset maintenance",
                "This control objective focuses on maintaining the availability and integrity of assets, including performance management, regular maintenance, and repairs to protect and extract the maximum value of the organization's IT investments.",
                &[
                    (
                        "asset-performance-management",
                        "Asset performance management",
                        "Monitor and optimize the performance and security of assets, including hardware and software.",
                    ),
                    (
                        "asset-maintenance-scheduling",
                        "Asset maintenance scheduling",
                        "Schedule and track maintenance activities for assets, including preventive maintenance and repairs.",
                    ),
                ],
            ),
            // The catalog publishes the lifecycle of an asset as an OBJECTIVE of its own,
            // beside inventory, classification and maintenance (its published ARN is
            // recorded in PUBLISHED_CATALOG_IDENTIFIERS below), met by the common controls
            // that govern an asset at each stage it passes through.
            (
                "asset-lifecycle-management",
                "Asset lifecycle management",
                "This control objective focuses on managing assets throughout their entire lifecycle, including acquisition, deployment, use, and retirement. This helps manage risks associated with asset costs by ensuring optimum asset productivity, performance, efficiency, and profitability.",
                &[
                    // The set published under this objective is one stage of that lifecycle
                    // each — acquisition, deployment, use and retirement, as the objective's
                    // published paragraph above enumerates them — and every entry's
                    // published identifier is recorded in PUBLISHED_CATALOG_IDENTIFIERS
                    // below.
                    (
                        "asset-acquisition",
                        "Asset acquisition",
                        "Assess potential security and compliance risks as part of the asset acquisition process.",
                    ),
                    (
                        "asset-deployment",
                        "Asset deployment",
                        "Configure assets securely prior to deployment in the environment. Confirm the proper integration of new assets with existing systems.",
                    ),
                    // The stage at which an asset is in service: the library publishes it
                    // as the management of an asset while it is used, and this entry
                    // carries the published wording.
                    (
                        "secure-asset-management",
                        "Secure asset management",
                        "Implement asset management processes to securely track, control, and document all organizational assets. Maintain configuration control of systems undergoing service, repair, or pending return to service.",
                    ),
                    (
                        "asset-retirement-and-disposition",
                        "Asset retirement and disposition",
                        "Retire and dispose of assets, including media, that are no longer needed. Securely erase or destroy any sensitive data before asset disposal.",
                    ),
                ],
            ),
            // The catalog publishes the loss of an asset — preventing it, responding to it
            // and recovering from it — as an OBJECTIVE of its own (its published ARN is
            // recorded in PUBLISHED_CATALOG_IDENTIFIERS below). The three entries below are
            // the common controls it publishes, each under the identifier the library names
            // it by and with the library's own published name and paragraph.
            (
                "asset-loss-prevention-response-and-recovery",
                "Asset loss prevention, response, and recovery",
                "This control objective focuses on preventing asset loss, and responding to and recovering lost, stolen, or damaged assets to contribute to the organization's profitability by reducing losses.",
                &[
                    (
                        "asset-loss-prevention-recovery-and-response",
                        "Asset loss prevention, recovery, and response",
                        "Define and implement actions to prevent the accidental or malicious loss or theft of assets their recovery. Include notification reporting to the appropriate authorities and stakeholders.",
                    ),
                    (
                        "asset-damage-prevention-and-response",
                        "Asset damage prevention and response",
                        "Define and implement procedures for preventing, managing, and mitigating asset damage, including implementing asset protection mechanisms, assessing the extent of any identified damage, and taking steps to repair or replace the asset.",
                    ),
                    (
                        "asset-security-incident-response",
                        "Asset security incident response",
                        "Define and implement procedures for identifying, assessing, and responding to asset-related security incidents..",
                    ),
                ],
            ),
            (
                "asset-handling",
                "Asset handling",
                "Handle and move assets and removable media so that the data they carry is not exposed.",
                &[
                    (
                        "removable-media-handling",
                        "Removable media handling",
                        "Restrict and record the use of removable media that can carry data out of the environment.",
                    ),
                    (
                        "asset-transfer-authorization",
                        "Asset transfer authorization",
                        "Authorize and record the movement of an asset into, out of or between facilities.",
                    ),
                ],
            ),
        ],
    ),
    (
        "business-continuity-and-recovery",
        "Business continuity and recovery",
        "This control domain focuses on planning and preparation of procedures and resources to ensure the continued operation of critical business functions in the event of a disruption, and to facilitate the recovery of normal operations afterwards.",
        &[
            // The library publishes this objective under the identifier recorded in
            // PUBLISHED_CATALOG_IDENTIFIERS below, under this name and with the paragraph
            // below, which is the library's own: a recorded response of `ListObjectives`
            // quotes it in full.
            (
                "crisis-and-emergency-management",
                "Crisis and emergency management",
                "This control objective focuses on the development and maintenance of plans and procedures to mitigate the effects of and recover from a crisis or emergency, and ensure that critical business functions can continue.",
                // The five common controls the library publishes under this objective, each
                // under the identifier it names that record by (recorded in
                // PUBLISHED_CATALOG_IDENTIFIERS below). The first three carry the library's
                // own published names; the other two are served under the remaining
                // identifiers the library publishes for this objective with their subject
                // written in the library's voice, which is all an entry whose published
                // wording this crate does not have can be served with.
                &[
                    (
                        "emergency-planning",
                        "Emergency planning",
                        "Develop, document, and maintain plans and procedures for responding to an emergency, including the roles, responsibilities, and actions each response calls for.",
                    ),
                    (
                        "emergency-communications-systems",
                        "Emergency communications systems",
                        "Provide and maintain the systems that alert and inform personnel, customers, and authorities during an emergency.",
                    ),
                    (
                        "emergency-training",
                        "Emergency training",
                        "Train personnel on the emergency plan, including evacuation routes, assembly points, and the responsibilities their role carries during an emergency.",
                    ),
                    (
                        "emergency-contact-maintenance",
                        "Emergency contact maintenance",
                        "Keep the contact details of responders, suppliers and authorities current.",
                    ),
                    (
                        "emergency-evacuation-and-standby-operation",
                        "Emergency evacuation and standby operation",
                        "Provide for evacuating a facility and for operating critical systems while it is unavailable.",
                    ),
                ],
            ),
            // The library publishes the restoration of a disrupted workload from the
            // copies held for that purpose as "Disaster recovery" (its published
            // identifier is recorded in PUBLISHED_CATALOG_IDENTIFIERS below), met by the
            // common controls below, and with the paragraph below, which is the library's
            // own: a recorded response of `ListObjectives` quotes it in full.
            (
                "disaster-recovery",
                "Disaster recovery",
                "This control objective focuses on the steps and technologies necessary to recover critical information resources in the event of a natural disaster, security event and/or incident, and/or system outage and ensure critical business functions can continue.",
                // The three common controls the library publishes under this objective, each
                // under the identifier it names that record by (recorded in
                // PUBLISHED_CATALOG_IDENTIFIERS below) and under the library's own name: the
                // planning of a recovery, and the two architectural properties that let a
                // workload survive the loss of what it runs on.
                &[
                    (
                        "disaster-recovery-and-planning",
                        "Disaster recovery and planning",
                        "Develop, document, and test plans for recovering critical information resources after a natural disaster, a security event or incident, or a system outage.",
                    ),
                    (
                        "high-availability-architecture",
                        "High availability architecture",
                        "Architect critical workloads so that they keep serving when a component, an Availability Zone, or a Region they depend on becomes unavailable.",
                    ),
                    (
                        "fault-tolerance-and-redundancy",
                        "Fault tolerance and redundancy",
                        "Provision redundant components and capacity, so that the failure of any one of them does not interrupt a critical business function.",
                    ),
                ],
            ),
            // The library publishes the planning and preparation that lets critical
            // business functions survive a disruption as "Business continuity", under the
            // identifier recorded in PUBLISHED_CATALOG_IDENTIFIERS below and with the
            // paragraph below, which is the library's own.
            (
                "business-continuity",
                "Business continuity",
                "This control objective focuses on developing and maintaining plans, procedures, and protocols that support an organization's ability to recover critical business functions in the event of a disruption, including backup and recovery and business impact analysis.",
                // The three common controls the library publishes under this objective, each
                // under the identifier it names that record by (recorded in
                // PUBLISHED_CATALOG_IDENTIFIERS below) and under the library's own name: the
                // continuity plan itself, the analysis its priorities come from, and the
                // backup and recovery this objective's published paragraph names.
                &[
                    (
                        "business-continuity-and-planning",
                        "Business continuity and planning",
                        "Develop, document, and maintain business continuity plans and procedures that keep critical business functions operating through a disruption.",
                    ),
                    (
                        "business-impact-analysis",
                        "Business impact analysis",
                        "Identify the business processes a disruption would affect, and the impact and loss their downtime would cause.",
                    ),
                    (
                        "backup-and-recovery-procedures",
                        "Backup and recovery procedures",
                        "Define, document, and test procedures for backing up data and systems on a defined schedule and for restoring them from those copies.",
                    ),
                ],
            ),
        ],
    ),
    (
        "data-protection",
        "Data protection",
        // The library's own paragraph for this domain, in full: a recorded response of
        // `ListDomains` quotes it to its closing sentence, and nothing of this table's
        // own wording is appended to it.
        "This control domain focuses on data protection measures and practices used to safeguard information, including confidentiality, integrity, and availability, while ensuring compliance with applicable laws and regulations governing data handling, cryptography, and encryption key management. This supports an organization's ability to safeguard important information from corruption, compromise, or loss.",
        &[
            // The library publishes encryption of data in transit and at rest as ONE
            // objective of this domain, under the identifier recorded in
            // PUBLISHED_CATALOG_IDENTIFIERS below: a recorded `ListObjectives` page carries
            // that one entry, so the key material, the stored data it protects and the
            // connections that carry it are the common controls of a single objective
            // rather than of two this project split it into. The paragraph is this table's
            // own voice.
            (
                "encryption-of-data-in-transit-and-at-rest",
                "Encryption of data in transit and at rest",
                "Encrypt data where it is stored and while it moves, and manage the keys that protect it.",
                &[
                    (
                        "encrypt-data-at-rest-in-storage-services",
                        "Encrypt data at rest in storage services",
                        "Require server-side encryption for data held by storage services.",
                    ),
                    (
                        "rotate-encryption-keys",
                        "Rotate encryption keys",
                        "Replace encryption key material on a defined schedule.",
                    ),
                    (
                        "restrict-encryption-key-access",
                        "Restrict encryption key access",
                        "Restrict who may use or administer a key to the identities that need it.",
                    ),
                    (
                        "customer-managed-key-use",
                        "Customer managed key use",
                        "Encrypt sensitive data with a key the organization manages rather than a default key.",
                    ),
                    (
                        "enforce-encryption-in-transit",
                        "Enforce encryption in transit",
                        "Require TLS for connections that carry data between endpoints.",
                    ),
                    (
                        "certificate-lifecycle-management",
                        "Certificate lifecycle management",
                        "Issue, renew and revoke the certificates that endpoints present.",
                    ),
                    (
                        "weak-protocol-deprecation",
                        "Weak protocol deprecation",
                        "Refuse protocol versions and cipher suites that are no longer considered safe.",
                    ),
                ],
            ),
            // The library publishes backing data up and restoring it as an objective of
            // the data protection domain, under the identifier recorded in
            // PUBLISHED_CATALOG_IDENTIFIERS below, with the name and the paragraph below in
            // full: a recorded `ListObjectives` page quotes all three. Its published
            // common-control set is not recorded in this project, so the common controls
            // below are the three subjects that paragraph itself names — regular backups,
            // offsite storage, and testing of the recovery procedure — written in this
            // table's voice and served under identifiers minted from their slugs, as every
            // entry whose published identifier this crate does not hold is.
            (
                "data-backup-and-recovery",
                "Data backup and recovery",
                "This control objective focuses on the implementation of backup and recovery procedures to ensure that data can be restored in the event of a data loss incident. This includes regular backups, offsite storage, and testing of backup and recovery procedures.",
                &[
                    (
                        "data-backup-scheduling",
                        "Data backup scheduling",
                        "Back up each class of data on the schedule its policy sets.",
                    ),
                    (
                        "offsite-backup-storage",
                        "Offsite backup storage",
                        "Hold a copy of each backup away from the environment that produced it.",
                    ),
                    (
                        "backup-restoration-testing",
                        "Backup restoration testing",
                        "Restore from a backup on a defined schedule, and record whether the restore succeeded.",
                    ),
                ],
            ),
            // The library publishes retaining data for its period and disposing of it
            // afterwards as "Data retention and disposal", under the identifier recorded in
            // PUBLISHED_CATALOG_IDENTIFIERS below, and with the paragraph below in full: a
            // recorded `ListObjectives` page quotes both. The slug stays as it is — it
            // never appears on the wire.
            //
            // The two common controls below are the two the library publishes under this
            // objective: the policies that govern how long data and records are kept, and
            // the disposal that ends their life. Each is served under the identifier the
            // library names it by (recorded in PUBLISHED_CATALOG_IDENTIFIERS below), under
            // the library's own name for THAT identifier, and with the library's own
            // paragraph as a recorded `ListCommonControls` page quotes it in full.
            (
                "data-lifecycle-management",
                "Data retention and disposal",
                "This control objective focuses on the implementation of policies for retaining and disposing of data in a secure and compliant manner. This includes securely deleting data from storage devices, wiping data from devices before disposal, and establishing retention periods for different types of data.",
                &[
                    (
                        "data-retention-and-records-management-policies",
                        "Data retention and records management policies",
                        "Define, document, and implement retention and records management policies for different types of data based on classification to meet legal, regulatory, and business requirements. This outlines the data retention period, how and where data should be stored and archived, and requirements for secure deletion and disposal.",
                    ),
                    (
                        "secure-disposal-of-data",
                        "Secure disposal of data",
                        "Define, document, and implement procedures for secure deletion of data from media, printed and digitally stored. This involves rendering the data unreadable via wiping, clearing, degaussing, shredding, etc. Ensure data disposal aligns with asset management and disposal procedures.",
                    ),
                ],
            ),
            (
                "data-loss-prevention",
                "Data loss prevention",
                "Find sensitive data, and detect its movement out of the environment.",
                &[
                    (
                        "sensitive-data-discovery",
                        "Sensitive data discovery",
                        "Scan data stores for sensitive data and record where it is held.",
                    ),
                    (
                        "data-egress-monitoring",
                        "Data egress monitoring",
                        "Monitor data leaving the environment and alert on transfers outside expected patterns.",
                    ),
                ],
            ),
            // The library publishes the integrity of data as "Data integrity", under the
            // identifier recorded in PUBLISHED_CATALOG_IDENTIFIERS below, and with the
            // paragraph below in full: a recorded `ListObjectives` page quotes both.
            //
            // The three common controls below are the three the library publishes under this
            // objective, each under the identifier it names that record by (recorded in
            // PUBLISHED_CATALOG_IDENTIFIERS below), under the library's own name for THAT
            // identifier, and with the library's own paragraph as a recorded
            // `ListCommonControls` page quotes it in full.
            (
                "data-integrity",
                "Data integrity",
                "This control objective focuses on data integrity, such as data validation, checksum verification, and digital signing, to ensure data is reliable and traceable to origin.",
                &[
                    (
                        "data-error-checking-and-correction",
                        "Data error checking and correction",
                        "Detect and correct errors in data.",
                    ),
                    (
                        "data-version-control",
                        "Data version control",
                        "Maintain different versions of data to enable recovery and comparison of previous state in case of data corruption or loss.",
                    ),
                    (
                        "data-integrity-and-non-repudiation",
                        "Data integrity and non-repudiation",
                        "Generate unique identifiers for data to enable change and corruption detection and provide authentication, non-repudiation, and integrity to data. This includes the implementation and use of hashing, checksum validation, and digital or electronic signatures.",
                    ),
                ],
            ),
            // The library publishes the classification of data and the handling that
            // follows from it as "Data classification and handling", under the identifier
            // recorded in PUBLISHED_CATALOG_IDENTIFIERS below, and its paragraph in full: a
            // recorded `ListObjectives` page quotes both. The four common controls it is met
            // by are the four the library publishes under it, each under the identifier
            // recorded below and under the library's own name for THAT identifier, and each
            // carries the library's paragraph as a recorded `ListCommonControls` page quotes
            // it in full.
            (
                "data-classification-and-handling",
                "Data classification and handling",
                "This control objective focuses on the classification of data based on its sensitivity and implementation of appropriate controls for handling and protecting data based on its classification. This includes data handling procedures, access controls, and data loss prevention (DLP) solutions to minimize the risk of data loss, corruption, or compromise.",
                &[
                    (
                        "data-classification-labeling",
                        "Data classification",
                        "Implement data classification mechanisms that categorize information based on type, sensitivity, and value to the organization should it be modified, stolen, or destroyed. Catalog the location of data to ensure protection mechanisms are in place based on the classification of the data.",
                    ),
                    (
                        "monitoring-for-sensitive-data",
                        "Monitoring for sensitive data",
                        "Implement data loss prevention solutions to automatically monitor for and remove or isolate sensitive data stored without authorization or transmitted insecurely. This may include monitoring files, databases, hard disks, and other storage as well as emails, web traffic, and communication channels.",
                    ),
                    (
                        "data-access-control",
                        "Control access to data",
                        "Implement access control measures to limit access to and view of data to only authorized individuals with a need to know anywhere data is stored or in transmitted.",
                    ),
                    // The slug stays as it is — it is internal, it is the hash input for the
                    // minted fallback ARN, and several rows reference it — while the name and
                    // the paragraph are the library's own.
                    (
                        "secure-data-handling-procedures",
                        "Data handling procedures",
                        "Develop procedures for handling data securely throughout its lifecycle, ensuring adherence to security policies based on classification and acceptable usage. Include data management procedures for segregation, protection, storage, transmission, availability, confidentiality, and integrity.",
                    ),
                ],
            ),
        ],
    ),
    (
        "identity-and-access-management",
        "Identity and access management",
        "This control domain focuses on identity and access management (IAM) policies and technologies used to control and manage access to digital resources, systems, and data based on the identity and roles of users and devices.",
        &[
            (
                "manage-access",
                "Manage access",
                "Grant and review the access that identities hold over resources.",
                &[
                    (
                        "require-multi-factor-authentication",
                        "Require multi-factor authentication",
                        "Require a second authentication factor for human access.",
                    ),
                    (
                        "least-privilege-permission-assignment",
                        "Least privilege permission assignment",
                        "Grant an identity only the permissions its task requires.",
                    ),
                    (
                        "periodic-access-review",
                        "Periodic access review",
                        "Review the access each identity holds on a defined schedule and remove what is no longer needed.",
                    ),
                    (
                        "privileged-access-approval",
                        "Privileged access approval",
                        "Approve, time-bound and record every grant of privileged access.",
                    ),
                    (
                        "emergency-access-procedure",
                        "Emergency access procedure",
                        "Provide a recorded break-glass path to privileged access for an emergency.",
                    ),
                ],
            ),
            (
                "limit-exposure",
                "Limit exposure",
                "Keep resources from being reachable more widely than intended.",
                &[
                    (
                        "restrict-public-access",
                        "Restrict public access",
                        "Keep resources from being made reachable from the public internet.",
                    ),
                    (
                        "restrict-cross-account-access",
                        "Restrict cross-account access",
                        "Allow access from another account only where a documented need exists.",
                    ),
                    (
                        "restrict-administrative-port-exposure",
                        "Restrict administrative port exposure",
                        "Keep administrative ports from being reachable from untrusted networks.",
                    ),
                ],
            ),
            (
                "identity-lifecycle-management",
                "Identity lifecycle management",
                "Create, change and remove identities in step with the roles the people and workloads hold.",
                &[
                    (
                        "identity-provisioning-and-deprovisioning",
                        "Identity provisioning and deprovisioning",
                        "Create an identity when a role starts, and remove it when the role ends.",
                    ),
                    (
                        "credential-rotation",
                        "Credential rotation",
                        "Replace long-lived credentials on a defined schedule.",
                    ),
                    (
                        "dormant-identity-removal",
                        "Dormant identity removal",
                        "Disable or remove identities that have not been used within a defined period.",
                    ),
                    (
                        "service-identity-inventory",
                        "Service identity inventory",
                        "Record the non-human identities in use, and what each one is for.",
                    ),
                ],
            ),
            (
                "authentication",
                "Authentication",
                "Establish that a principal is who it claims to be before granting it access.",
                &[
                    (
                        "password-strength-enforcement",
                        "Password strength enforcement",
                        "Enforce length, complexity and reuse rules on passwords.",
                    ),
                    (
                        "federated-single-sign-on",
                        "Federated single sign-on",
                        "Authenticate workforce users through a central identity provider rather than local credentials.",
                    ),
                    (
                        "session-timeout-enforcement",
                        "Session timeout enforcement",
                        "End an authenticated session after a period of inactivity or a maximum lifetime.",
                    ),
                    (
                        "failed-authentication-lockout",
                        "Failed authentication lockout",
                        "Lock or throttle an identity after repeated failed authentication attempts.",
                    ),
                ],
            ),
        ],
    ),
    (
        // The library publishes the recording of activity and the accountability that
        // rests on it as "Log monitoring and accountability", under the identifier
        // recorded in PUBLISHED_CATALOG_IDENTIFIERS below: that is the name a recorded
        // `ListDomains` page carries for this domain. The slug stays as it is — it never
        // appears on the wire, and it is the hash input for the entries this table
        // records no published identifier for. The paragraph below is the library's own,
        // in full: a recorded `ListDomains` page quotes it to its closing sentence, and
        // nothing of this table's own wording is appended to it.
        "logging-and-monitoring",
        "Log monitoring and accountability",
        "This control domain focuses on the organization's ability to maintain complete and accurate audit and security log records to reduce the risk of fraud, unauthorized access and modification of data, and data loss, theft, or misuse. This involves establishing logging criteria and thresholds, maintaining logs in accordance with data backup and retention policies and procedures, integrating monitoring processes with the organization's incident response function, and securely purging audit and log records at the end of their lifecycle.",
        &[
            (
                "manage-logs",
                "Manage logs",
                "Capture, retain and protect records of activity.",
                &[
                    (
                        "enable-centralized-logging",
                        "Enable centralized logging",
                        "Record activity to a central, tamper-resistant log store.",
                    ),
                    (
                        "log-retention-enforcement",
                        "Log retention enforcement",
                        "Retain logs for the period the organization's policy and its regulators require.",
                    ),
                    (
                        "log-integrity-protection",
                        "Log integrity protection",
                        "Protect stored logs from modification and deletion, including by the identities they record.",
                    ),
                    (
                        "log-coverage-review",
                        "Log coverage review",
                        "Review which systems send logs, and close the gaps the review finds.",
                    ),
                ],
            ),
            (
                "monitoring-and-alerting",
                "Monitoring and alerting",
                "Watch recorded activity for the events that need a response, and raise them to someone who can act.",
                &[
                    (
                        "security-event-alerting",
                        "Security event alerting",
                        "Alert a responder when a monitored security event occurs.",
                    ),
                    (
                        "anomalous-activity-detection",
                        "Anomalous activity detection",
                        "Detect activity that departs from an established baseline.",
                    ),
                    (
                        "alarm-response-procedure",
                        "Alarm response procedure",
                        "Define who responds to each alarm, and how the response is recorded.",
                    ),
                    (
                        "clock-synchronization",
                        "Clock synchronization",
                        "Synchronize system clocks to a common time source, so that recorded events can be correlated.",
                    ),
                ],
            ),
        ],
    ),
    (
        "network-security",
        "Network security",
        // The library's own paragraph for this domain, in full: a recorded response of
        // `ListDomains` quotes it, and nothing of this table's own wording is added to it.
        "This control domain focuses on the practices and technologies used to protect computer networks from unauthorized access, attacks, and data breaches, while ensuring confidentiality, integrity, and availability of network resources.",
        &[
            (
                "network-segmentation",
                "Network segmentation",
                "Separate networks so that a compromise in one does not reach the rest.",
                &[
                    (
                        "network-boundary-protection",
                        "Network boundary protection",
                        "Mediate traffic between networks of different trust levels at a controlled boundary.",
                    ),
                    (
                        "private-subnet-placement",
                        "Private subnet placement",
                        "Place workloads that need no inbound internet access in networks that have none.",
                    ),
                    (
                        "workload-network-isolation",
                        "Workload network isolation",
                        "Separate workloads of different sensitivity into different network segments.",
                    ),
                ],
            ),
            (
                "network-traffic-control",
                "Network traffic control",
                "Allow only the network traffic a workload needs, in either direction.",
                &[
                    (
                        "inbound-traffic-restriction",
                        "Inbound traffic restriction",
                        "Allow inbound traffic only from the sources, and to the ports, a workload requires.",
                    ),
                    (
                        "outbound-traffic-restriction",
                        "Outbound traffic restriction",
                        "Restrict outbound traffic to the destinations a workload requires.",
                    ),
                    (
                        "web-application-firewall-deployment",
                        "Web application firewall deployment",
                        "Inspect and filter requests to a public web application.",
                    ),
                    (
                        "remote-access-protection",
                        "Remote access protection",
                        "Carry remote administrative access over an authenticated, encrypted channel.",
                    ),
                ],
            ),
            (
                "network-threat-protection",
                "Network threat protection",
                "Detect and absorb the attacks that arrive over the network.",
                &[
                    (
                        "intrusion-detection-deployment",
                        "Intrusion detection deployment",
                        "Inspect network traffic for known attack patterns and alert on them.",
                    ),
                    (
                        "denial-of-service-protection",
                        "Denial of service protection",
                        "Protect internet-facing endpoints against volumetric and application-layer floods.",
                    ),
                    (
                        "domain-name-resolution-protection",
                        "Domain name resolution protection",
                        "Resolve names through a controlled resolver, and detect lookups of malicious domains.",
                    ),
                ],
            ),
        ],
    ),
    (
        // The library publishes this domain under this name and under the identifier
        // recorded in PUBLISHED_CATALOG_IDENTIFIERS below; the paragraph below is the
        // library's own, as a recorded `ListDomains` page quotes it.
        "physical-security",
        "Physical security",
        "This control domain focuses on physical security measures and practices used to protect physical assets, such as buildings and equipment, from unauthorized access, theft, damage, or interference.",
        &[
            (
                "physical-access-control",
                "Physical access control",
                "Admit to a facility only the people authorized to be there, and record who entered.",
                &[
                    (
                        "facility-access-authorization",
                        "Facility access authorization",
                        "Authorize physical access to a facility by role, and withdraw it when the role ends.",
                    ),
                    (
                        "visitor-access-logging",
                        "Visitor access logging",
                        "Record visitors, escort them, and distinguish them from staff.",
                    ),
                    (
                        "physical-access-review",
                        "Physical access review",
                        "Review who holds physical access on a defined schedule.",
                    ),
                    (
                        "physical-access-monitoring",
                        "Physical access monitoring",
                        "Monitor entry points, and retain the recordings for a defined period.",
                    ),
                    (
                        "delivery-area-separation",
                        "Delivery area separation",
                        "Keep delivery and loading areas separate from areas that hold systems or data.",
                    ),
                ],
            ),
            (
                "environmental-protection",
                "Environmental protection",
                "Protect equipment from fire, from power loss, and from conditions it cannot operate in.",
                &[
                    (
                        "fire-detection-and-suppression",
                        "Fire detection and suppression",
                        "Detect and suppress fire in the areas that hold equipment.",
                    ),
                    (
                        "power-redundancy",
                        "Power redundancy",
                        "Provide backup power, so that equipment survives a loss of the utility supply.",
                    ),
                    (
                        "environmental-condition-monitoring",
                        "Environmental condition monitoring",
                        "Monitor temperature and humidity where equipment operates, and alert outside its range.",
                    ),
                    (
                        "water-damage-protection",
                        "Water damage protection",
                        "Protect equipment areas against leaks and flooding.",
                    ),
                ],
            ),
            (
                "physical-media-protection",
                "Physical media protection",
                "Store, move and destroy physical media so that the data on it stays protected.",
                &[
                    (
                        "media-storage-protection",
                        "Media storage protection",
                        "Store media holding sensitive data in a secured, access-controlled location.",
                    ),
                    (
                        "media-destruction",
                        "Media destruction",
                        "Destroy media so that the data it held cannot be recovered.",
                    ),
                    (
                        "media-transport-protection",
                        "Media transport protection",
                        "Protect and record media while it is in transit.",
                    ),
                ],
            ),
        ],
    ),
    // The library's own paragraph for this domain, as a recorded response of `ListDomains`
    // quotes it in full. The paragraph is what fixes the domain's scope: it names "system
    // and software development, change, and configuration management processes used to
    // plan, design, develop, test, implement, and maintain software and systems", so the
    // baseline a system is brought up from and the protection of the endpoints it runs on
    // are objectives of THIS domain rather than of a configuration-management domain of
    // this project's own, which the library does not publish.
    (
        "secure-development-lifecycle-and-change-management",
        "Secure development lifecycle and change management",
        "This control domain focuses on system and software development, change, and configuration management processes used to plan, design, develop, test, implement, and maintain software and systems, while ensuring that changes are managed effectively and do not negatively impact environment stability or security.",
        &[
            (
                "configuration-baselines",
                "Configuration baselines",
                "Define the configuration a system starts from, and detect departures from it.",
                &[
                    (
                        "hardened-baseline-configuration",
                        "Hardened baseline configuration",
                        "Build systems from a baseline that disables the services and accounts they do not need.",
                    ),
                    (
                        "configuration-drift-detection",
                        "Configuration drift detection",
                        "Detect configuration that no longer matches the approved baseline.",
                    ),
                    (
                        "approved-machine-image-use",
                        "Approved machine image use",
                        "Deploy workloads only from images the organization has approved.",
                    ),
                    (
                        "configuration-change-recording",
                        "Configuration change recording",
                        "Record configuration changes, so that a system's history can be reconstructed.",
                    ),
                ],
            ),
            (
                "endpoint-protection",
                "Endpoint protection",
                "Protect the workstations and servers that run the organization's workloads.",
                &[
                    (
                        "malware-protection",
                        "Malware protection",
                        "Detect and block malicious code on endpoints and in uploaded content.",
                    ),
                    (
                        "endpoint-configuration-enforcement",
                        "Endpoint configuration enforcement",
                        "Enforce disk encryption, screen lock and patch level on endpoints.",
                    ),
                    (
                        "application-allowlisting",
                        "Application allowlisting",
                        "Allow only approved software to run on an endpoint.",
                    ),
                ],
            ),
            (
                "change-management",
                "Change management",
                "Review and approve changes before they reach a workload.",
                &[
                    (
                        "change-request-and-approval",
                        "Change request and approval",
                        "Define, document, implement, and maintain a formal process for submitting and approving change requests. Change requests should outline the proposed changes, their impact, and any associated risks. The requests should then be reviewed and approved by the appropriate stakeholders, ensuring that changes are properly assessed, authorized, and tracked.",
                    ),
                    (
                        "change-deployment-and-automation",
                        "Change deployment and automation",
                        "Implement an automated change deployment pipeline that automates deployment of systems, software, and infrastructure as code (IaC) to production environments through a controlled and consistent process. Enforce automated security controls, perform validation checks, and provide a rollback mechanism in case of deployment failures.",
                    ),
                    // The record the library names by an identifier is the one served under
                    // it: this identifier is the library's for "Rollback and recovery
                    // procedures", so that record carries it and its published paragraph.
                    (
                        "rollback-and-recovery-procedures",
                        "Rollback and recovery procedures",
                        "Define, document, and implement procedures for rolling back changes and patches that cause disruptions, system failures, adverse effects, or compatibility issues. This includes maintaining backup copies of systems and data prior to implementing changes, and ensuring the capability to restore them in a timely manner. Test rollback procedures regularly and implement recovery procedure to recover from data loss or service interruptions.",
                    ),
                    // The library publishes the documentation of every change — its nature,
                    // its approvals, its change log and the stakeholders it is communicated
                    // to — under this identifier, so that record carries it and its
                    // published name and paragraph.
                    (
                        "change-management-processes",
                        "Change management processes",
                        "Document all changes made to systems or applications, including the nature of the change, reason, the persons involved in requesting, implementing, approving, and deploying the change, and the date and time of the change. Changes should be tested upon deployment to verify no adverse impacts. A change log should be readily accessible for review and audits. Implement communication protocols to notify relevant stakeholders of upcoming changes, their impact, and any required actions on their part. Update documentation and implement applicable controls upon completion of significant changes.",
                    ),
                ],
            ),
            (
                "code-review-and-testing",
                "Code review and testing",
                "Review and test a change to code before it is released.",
                &[
                    (
                        "peer-code-review",
                        "Peer code review",
                        "Have a change to source code reviewed by someone other than its author.",
                    ),
                    (
                        "development-testing",
                        "Development testing",
                        "Test a change in a development or test environment before it is released.",
                    ),
                    (
                        "static-application-security-testing",
                        "Static application security testing",
                        "Analyze source code for security defects as part of the build.",
                    ),
                    (
                        "dependency-vulnerability-review",
                        "Dependency vulnerability review",
                        "Check third-party dependencies for known vulnerabilities before release.",
                    ),
                    (
                        "secure-coding-standards",
                        "Secure coding standards",
                        "Publish the coding standards a change is reviewed against.",
                    ),
                ],
            ),
            (
                "release-management",
                "Release management",
                "Control what is released, by whom, and from which artifacts.",
                &[
                    (
                        "artifact-integrity-verification",
                        "Artifact integrity verification",
                        "Verify that a deployed artifact is the one that was built and approved.",
                    ),
                    (
                        "deployment-pipeline-authorization",
                        "Deployment pipeline authorization",
                        "Restrict who may deploy to production, and record each deployment.",
                    ),
                    (
                        "secret-exclusion-from-source",
                        "Secret exclusion from source",
                        "Keep credentials and keys out of source repositories and build artifacts.",
                    ),
                ],
            ),
        ],
    ),
    (
        "incident-management",
        "Incident management",
        // The library's own paragraph for this domain, as a recorded response of
        // `ListDomains` quotes it in full.
        "This control domain focuses on incident management processes including, identifying, analyzing, and resolving security incidents, to restore normal operations quickly and reduce the risk of adverse impact to business operations.",
        &[
            (
                "incident-detection-and-reporting",
                "Incident detection and reporting",
                "Make an incident known to the people who handle it, and classify what it is.",
                &[
                    (
                        "incident-reporting-channel",
                        "Incident reporting channel",
                        "Publish a channel on which staff and customers report a suspected incident.",
                    ),
                    (
                        "incident-severity-classification",
                        "Incident severity classification",
                        "Classify an incident's severity, so that the response matches its impact.",
                    ),
                    (
                        "incident-detection-monitoring",
                        "Incident detection monitoring",
                        "Watch security telemetry for the signals that start an incident.",
                    ),
                ],
            ),
            (
                "incident-handling",
                "Incident handling",
                "Contain, eradicate and recover from an incident under a defined plan, and preserve what it leaves behind.",
                &[
                    (
                        "incident-response-plan",
                        "Incident response plan",
                        "Maintain a plan naming the roles, steps and decisions for handling an incident.",
                    ),
                    (
                        "forensic-evidence-preservation",
                        "Forensic evidence preservation",
                        "Preserve the logs, images and artifacts needed to investigate an incident.",
                    ),
                    (
                        "incident-containment-procedure",
                        "Incident containment procedure",
                        "Define how an affected system or identity is isolated during an incident.",
                    ),
                    (
                        "post-incident-review",
                        "Post-incident review",
                        "Review a closed incident, and record the corrective actions it produced.",
                    ),
                    (
                        "breach-notification",
                        "Breach notification",
                        "Notify the affected parties and authorities within the period the law requires.",
                    ),
                ],
            ),
        ],
    ),
    // The library's own paragraph for this domain, as a recorded response of `ListDomains`
    // quotes it in full. The paragraph fixes the domain's scope: it names "managing IT
    // risks, vulnerability management, and security testing programs" and "conducting
    // different types of security assessments and monitoring of the organization's
    // infrastructure and software", so finding and removing the vulnerabilities a system
    // carries, and assessing and then monitoring the suppliers the organization depends
    // on, are objectives of THIS domain rather than of a configuration-management or a
    // third-party-management domain of this project's own, neither of which the library
    // publishes. The policies that treat a risk belong to the security strategy,
    // governance and compliance domain below, whose paragraph names them.
    (
        "risk-management-and-security-assessments",
        "Risk management and security assessments",
        "This control domain focuses on managing IT risks, vulnerability management, and security testing programs for identifying, prioritizing, and addressing security threats and vulnerabilities in systems, applications, and networks. This involves conducting different types of security assessments and monitoring of the organization's infrastructure and software to identify risks, threats, and vulnerabilities to reduce the risk of attacks and exploitation by malicious actors.",
        &[
            (
                "risk-management",
                "Risk management",
                "Identify, record and treat the risks the organization carries.",
                &[
                    (
                        "risk-assessment-cadence",
                        "Risk assessment cadence",
                        "Assess risk on a defined schedule, and whenever the environment changes materially.",
                    ),
                    (
                        "risk-register-maintenance",
                        "Risk register maintenance",
                        "Record identified risks, their owners and their treatment in a register.",
                    ),
                    (
                        "risk-treatment-approval",
                        "Risk treatment approval",
                        "Have an accountable owner approve or accept the treatment of each risk.",
                    ),
                ],
            ),
            (
                "patch-and-vulnerability-management",
                "Patch and vulnerability management",
                "Find the vulnerabilities a system carries, and remove them within a defined period.",
                &[
                    (
                        "vulnerability-scanning",
                        "Vulnerability scanning",
                        "Scan systems and images for known vulnerabilities on a defined schedule.",
                    ),
                    (
                        "patch-deployment-schedule",
                        "Patch deployment schedule",
                        "Apply security patches within a period set by the severity of what they fix.",
                    ),
                    (
                        "end-of-support-software-removal",
                        "End-of-support software removal",
                        "Remove or replace software that no longer receives security fixes.",
                    ),
                    (
                        "penetration-testing",
                        "Penetration testing",
                        "Have a tester attempt to defeat the controls, and remediate what the test finds.",
                    ),
                ],
            ),
            (
                "supplier-risk-assessment",
                "Supplier risk assessment",
                "Assess the risk a supplier carries before it is engaged.",
                &[
                    (
                        "vendor-security-assessment",
                        "Vendor security assessment",
                        "Assess a supplier's security controls before it handles data or systems.",
                    ),
                    (
                        "supplier-contract-security-terms",
                        "Supplier contract security terms",
                        "Require security, privacy and notification terms in a supplier contract.",
                    ),
                    (
                        "supplier-inventory",
                        "Supplier inventory",
                        "Record the suppliers in use, and the data or systems each one touches.",
                    ),
                ],
            ),
            (
                "supplier-monitoring",
                "Supplier monitoring",
                "Watch a supplier's access and assurance for as long as the engagement lasts, and close it out properly.",
                &[
                    (
                        "subservice-organization-monitoring",
                        "Subservice organization monitoring",
                        "Review a supplier's assurance reports for the period it served.",
                    ),
                    (
                        "supplier-access-termination",
                        "Supplier access termination",
                        "Remove a supplier's access when its engagement ends.",
                    ),
                    (
                        "supplier-incident-notification",
                        "Supplier incident notification",
                        "Require a supplier to report the incidents that affect the organization's data.",
                    ),
                ],
            ),
        ],
    ),
    // The library publishes security strategy and program management as a domain of its
    // own, under the identifier recorded in PUBLISHED_CATALOG_IDENTIFIERS below and with
    // the name and the paragraph below in full: a recorded `ListDomains` page quotes both.
    // The paragraph names "development and maintenance of security governance policies,
    // security awareness and training programs, and acceptable use policies", so the
    // policies the organization operates by, and the people who are screened for and
    // trained on them, are the objectives published under it rather than under a
    // workforce-management domain of this project's own, which the library does not
    // publish.
    (
        "security-strategy-governance-and-compliance",
        "Security strategy, governance, and compliance",
        "This control domain focuses on security strategies and program management, including development and maintenance of security governance policies, security awareness and training programs, and acceptable use policies. It also includes compliance program management ensuring that organizations comply with relevant regulations and industry standards.",
        &[
            (
                "policy-management",
                "Policy management",
                "Publish the rules the organization operates by, and keep them current.",
                &[
                    (
                        "security-policy-publication",
                        "Security policy publication",
                        "Publish security policies, and make them available to everyone they bind.",
                    ),
                    (
                        "policy-exception-approval",
                        "Policy exception approval",
                        "Record, time-bound and approve every exception to a policy.",
                    ),
                    (
                        "periodic-policy-review",
                        "Periodic policy review",
                        "Review and reapprove policies at a defined interval.",
                    ),
                ],
            ),
            (
                "personnel-security",
                "Personnel security",
                "Establish who the organization engages, and what they have agreed to, before granting access.",
                &[
                    (
                        "background-verification",
                        "Background verification",
                        "Verify a candidate's background before granting access, where law allows.",
                    ),
                    (
                        "confidentiality-agreement",
                        "Confidentiality agreement",
                        "Have personnel accept confidentiality terms before they handle data.",
                    ),
                    (
                        "termination-procedure",
                        "Termination procedure",
                        "Withdraw access, assets and credentials when an engagement ends.",
                    ),
                ],
            ),
            (
                "security-awareness-and-training",
                "Security awareness and training",
                "Teach personnel the behavior the controls depend on.",
                &[
                    (
                        "security-awareness-training",
                        "Security awareness training",
                        "Train personnel on their security responsibilities on joining, and on a recurring schedule.",
                    ),
                    (
                        "role-based-security-training",
                        "Role-based security training",
                        "Give personnel in sensitive roles training specific to those roles.",
                    ),
                    (
                        "phishing-simulation",
                        "Phishing simulation",
                        "Exercise personnel against simulated phishing, and train on the result.",
                    ),
                ],
            ),
        ],
    ),
    // The library publishes the practices that keep an organization in accordance with
    // the law as a domain of its own, under the identifier recorded in
    // PUBLISHED_CATALOG_IDENTIFIERS below and with the paragraph below, which is the
    // library's own: "practices, systems, or actions that are in accordance with
    // established laws and regulations". Tracking the obligations the organization is
    // held to, and the obligations the law imposes over personal data — the notice and
    // the basis for collecting it, and the requests a person may make about their own
    // data — are therefore the objectives published under THIS domain, rather than under
    // a data-privacy domain of this project's own, which the library does not publish.
    (
        "legal",
        "Legal",
        "This control domain focuses on legal matters encompassing practices, systems, or actions that are in accordance with established laws and regulations.",
        &[
            (
                "compliance-management",
                "Compliance management",
                "Track the obligations the organization is held to, and the evidence that it meets them.",
                &[
                    (
                        "regulatory-requirement-tracking",
                        "Regulatory requirement tracking",
                        "Record the laws, regulations and contracts that apply, and who owns each.",
                    ),
                    (
                        "independent-audit",
                        "Independent audit",
                        "Have the controls assessed by an assessor independent of the operators.",
                    ),
                    (
                        "control-evidence-retention",
                        "Control evidence retention",
                        "Retain the evidence that a control operated, for the period an assessor needs.",
                    ),
                ],
            ),
            (
                "privacy-notice-and-consent",
                "Privacy notice and consent",
                "Tell people what is collected and why, and record the basis for collecting it.",
                &[
                    (
                        "privacy-notice-publication",
                        "Privacy notice publication",
                        "Publish what personal data is collected, why, and how long it is kept.",
                    ),
                    (
                        "consent-capture",
                        "Consent capture",
                        "Record consent where it is the basis for processing, and allow it to be withdrawn.",
                    ),
                    (
                        "purpose-limitation",
                        "Purpose limitation",
                        "Use personal data only for the purposes it was collected for.",
                    ),
                ],
            ),
            (
                "data-subject-rights",
                "Data subject rights",
                "Answer a person's requests about their own data within the period the law allows.",
                &[
                    (
                        "data-subject-request-handling",
                        "Data subject request handling",
                        "Answer access, correction and deletion requests within the statutory period.",
                    ),
                    (
                        "data-subject-request-records",
                        "Data subject request records",
                        "Record each data subject request, and how it was answered.",
                    ),
                    (
                        "cross-border-transfer-safeguards",
                        "Cross-border transfer safeguards",
                        "Put a lawful safeguard in place before personal data crosses a border.",
                    ),
                ],
            ),
        ],
    ),
];

/// The instant the Control Catalog published the common-control library, in seconds
/// since the Unix epoch.
///
/// Every entry of the library carries it as both `CreateTime` ("[t]he time when the
/// domain was created") and `LastUpdateTime` ("[t]he time when the domain was most
/// recently updated", equal to the creation instant until a revision moves it)
/// (`smithy_query(query="shape", shape="DomainSummary,ObjectiveSummary",
/// model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`):
/// the library is published as a WHOLE — one publication, one instant for the domains,
/// the objectives under them and the common controls under those — so an entry is not
/// dated by its position in the table, and two entries published together cannot be
/// dated a day apart.
pub(super) const LIBRARY_PUBLICATION_TIME: i64 = 1_710_288_000;

/// The opaque identifier the catalog's published ARN carries for an ontology entry:
/// `(kind, slug, identifier)`, where `kind` is the resource segment of the entry's ARN
/// (`domain`, `objective` or `common-control`), so an entry is recorded for the kind it
/// is published as and two kinds that share a slug cannot take each other's identifier.
///
/// Source: the Control Catalog's own published ontology, which names every domain by
/// `arn:{PARTITION}:controlcatalog:::domain/{identifier}`, every objective by
/// `arn:{PARTITION}:controlcatalog:::objective/{identifier}` and every common control by
/// `arn:{PARTITION}:controlcatalog:::common-control/{identifier}`. The identifier is
/// assigned by Amazon Web Services and derivable from nothing in the request, yet it is
/// part of the entry's published identity rather than a per-run value: the library is
/// account-independent and read-only, so one identifier names the domain, objective or
/// common control for every caller, in every partition and on every run — a client
/// harvests it from `ListDomains` / `ListObjectives` / `ListCommonControls` or from a
/// `COMMON_CONTROL` control mapping and feeds it back as an `ObjectiveFilter.Domains` or
/// `CommonControlFilter.Objectives` entry, or joins it to its own records, so an
/// identifier of this emulator's own making resolves nowhere for a client holding the
/// published one.
///
/// An objective or a common control this table does not name is served under an
/// identifier minted from its slug (see `super::catalog_id`), which is all an entry whose
/// published identifier is not recorded here can be served under. Every DOMAIN is
/// recorded here ([`every_domain_has_a_published_identifier`]): a recorded `ListDomains`
/// page is the whole published domain set, so a domain is published only if this table
/// names it.
const PUBLISHED_CATALOG_IDENTIFIERS: &[(&str, &str, &str)] = &[
    (DOMAIN, "asset-management", "d4msesd9vvmzmmuvlv06m92uq"),
    (
        DOMAIN,
        "business-continuity-and-recovery",
        "33mjpzadrlwo1by3c1012ai5i",
    ),
    (DOMAIN, "data-protection", "884eyhr622uy73h6i1mjb9lfb"),
    (
        DOMAIN,
        "identity-and-access-management",
        "avh1ncrx6oyndrbsv0rfywvat",
    ),
    (
        DOMAIN,
        "secure-development-lifecycle-and-change-management",
        "eyrstdrz8kmo28x5j8vgal6au",
    ),
    (DOMAIN, "incident-management", "acslzu9jr992jv4hjejegjnf0"),
    (DOMAIN, "legal", "1yz9ep0ymkt1vufn0y3kyyhzv"),
    (DOMAIN, "network-security", "2oc9yao2szxsquya737481hw9"),
    (
        DOMAIN,
        "logging-and-monitoring",
        "996b3qixyfm57kat9vwwu8hy1",
    ),
    (DOMAIN, "physical-security", "bn9ck1b74fp4b4wdysq0fanpc"),
    (
        DOMAIN,
        "risk-management-and-security-assessments",
        "70qzkmyi2s3oxheokg6jqqiy7",
    ),
    (
        DOMAIN,
        "security-strategy-governance-and-compliance",
        "bqimrxnye01kph8z4lvy0ndp8",
    ),
    (
        OBJECTIVE,
        "asset-inventory-management",
        "ad11p1961s8erra9m185wa1nn",
    ),
    (OBJECTIVE, "asset-classification", "90gifwthorhxhxq7m0rtss98u"),
    (OBJECTIVE, "asset-maintenance", "3frxxgl64u9kzttiuheywykf7"),
    (
        OBJECTIVE,
        "asset-lifecycle-management",
        "5ve4jodybrg8wnky75fp50sbf",
    ),
    (
        OBJECTIVE,
        "asset-loss-prevention-response-and-recovery",
        "ags5wgkyvwriix77zegtwhyo9",
    ),
    (OBJECTIVE, "change-management", "14qj3s9axkdma059lhktc14dx"),
    // The objectives the library publishes under the data protection domain: the
    // classification of data and the handling that follows from it, the integrity of the
    // data itself, and its retention and disposal.
    (
        OBJECTIVE,
        "data-classification-and-handling",
        "ckq1iu6726fp2eyp3zhbctae4",
    ),
    (OBJECTIVE, "data-integrity", "b25jm3r1yz5pci8y4xkc95aeu"),
    (
        OBJECTIVE,
        "data-lifecycle-management",
        "dn3wq6cvz5qfa1wjmjmtq6daq",
    ),
    (
        OBJECTIVE,
        "encryption-of-data-in-transit-and-at-rest",
        "6zexoeom75aipfqx1qfamrld7",
    ),
    (
        OBJECTIVE,
        "data-backup-and-recovery",
        "520c82jer41cccy0v1yk0y2b4",
    ),
    // The objectives the library publishes under the business continuity and recovery
    // domain.
    (OBJECTIVE, "business-continuity", "9l3arklghxiyc6ehiknf70gti"),
    (OBJECTIVE, "disaster-recovery", "8fub2rjbldjmrseky5zqny6b0"),
    (
        OBJECTIVE,
        "crisis-and-emergency-management",
        "3s5p8yvz8hb972himz4wdvag5",
    ),
    // The common controls published under the `asset-inventory-management` objective.
    (
        COMMON_CONTROL,
        "maintain-an-asset-inventory",
        "1ukpmkewk4i92tjmhsvewi4y7",
    ),
    (
        COMMON_CONTROL,
        "asset-inventory-reconciliation",
        "d4s7ik8fgv8082v3x31hifzcc",
    ),
    (
        COMMON_CONTROL,
        "unauthorized-asset-management",
        "c0qrxhefhmxkbq22tiejp3enn",
    ),
    (
        COMMON_CONTROL,
        "asset-inventory-analysis-and-reporting",
        "1tejgq26c0djpzgskw31uscm4",
    ),
    (COMMON_CONTROL, "asset-tracking", "5u2qgwuw3z1y0lrof60yf6264"),
    // The two entries below are served under the identifiers the catalog publishes for
    // them, each carrying the library's own name and paragraph for THAT identifier.
    (
        COMMON_CONTROL,
        "asset-status-tracking",
        "ec1fxlvgtcxlf2nzremqcca7r",
    ),
    (
        COMMON_CONTROL,
        "asset-ownership",
        "eg1hxxu2e77a7w2wv79quwaxl",
    ),
    // The common controls published under the `asset-classification` objective.
    (COMMON_CONTROL, "asset-valuation", "7encqm6cfsw704eoahh3ujr7y"),
    (COMMON_CONTROL, "asset-sensitivity", "3t7xstyxx02pdwx9qas1h0quh"),
    (COMMON_CONTROL, "asset-criticality", "dlukqke1ha1ean2txc1juehes"),
    (
        COMMON_CONTROL,
        "asset-classification-and-categorization",
        "5m9jk2j28m8m4nr53u4c3br0h",
    ),
    (COMMON_CONTROL, "asset-labeling", "gr180qll01cux9k41amnf002"),
    // The common controls published under the `asset-lifecycle-management` objective.
    (
        COMMON_CONTROL,
        "asset-acquisition",
        "aaaq1vhzpslfrk1o4hvgk3ti4",
    ),
    (COMMON_CONTROL, "asset-deployment", "eboqkjlzo44e0ia5wba1770tw"),
    (
        COMMON_CONTROL,
        "secure-asset-management",
        "76akwzuoa1j6cxqfsorr12e9k",
    ),
    (
        COMMON_CONTROL,
        "asset-retirement-and-disposition",
        "bme9uq29isv0jdrdy4yj2c702",
    ),
    // The common controls published under the
    // `asset-loss-prevention-response-and-recovery` objective.
    (
        COMMON_CONTROL,
        "asset-loss-prevention-recovery-and-response",
        "4kdrp1fqw2zy6shq95defui2y",
    ),
    (
        COMMON_CONTROL,
        "asset-damage-prevention-and-response",
        "6rxe3eaojbhyha52wtvahsjxn",
    ),
    (
        COMMON_CONTROL,
        "asset-security-incident-response",
        "6i6o73iaofk1dk6h4rgm6sccd",
    ),
    // The common controls published under the `asset-maintenance` objective.
    (
        COMMON_CONTROL,
        "asset-performance-management",
        "ez1ccu4xkxrmlekcvjqo3jk59",
    ),
    (
        COMMON_CONTROL,
        "asset-maintenance-scheduling",
        "ez4hcdf2fpirhuyojurkval9w",
    ),
    // The common controls published under the `change-management` objective.
    (
        COMMON_CONTROL,
        "change-request-and-approval",
        "1nxqoydhsjdyboc4frsrrmev",
    ),
    (
        COMMON_CONTROL,
        "change-deployment-and-automation",
        "8xy67kb7kojr38ozqpmrm60d7",
    ),
    (
        COMMON_CONTROL,
        "rollback-and-recovery-procedures",
        "2o50zyyv219ir9r7brjq0y37f",
    ),
    (
        COMMON_CONTROL,
        "change-management-processes",
        "bgzs5hpn3gsbmtvdzi7vuu7nb",
    ),
    // The four common controls the library publishes under the
    // `data-classification-and-handling` objective, each carrying the name and the
    // paragraph the library publishes for it.
    (
        COMMON_CONTROL,
        "data-classification-labeling",
        "32yq7wk3um50mmjw839j9hcbj",
    ),
    (
        COMMON_CONTROL,
        "monitoring-for-sensitive-data",
        "6tf0qav5855yz3g2lqn9dajnp",
    ),
    (
        COMMON_CONTROL,
        "data-access-control",
        "epec2gl08tc9h34eje10vywyo",
    ),
    (
        COMMON_CONTROL,
        "secure-data-handling-procedures",
        "k4b8tmnadiv915jzngfb56ck",
    ),
    // The three common controls the library publishes under the `data-integrity`
    // objective.
    (
        COMMON_CONTROL,
        "data-error-checking-and-correction",
        "dvuethdn6sc68qllzn7bi1ngz",
    ),
    (
        COMMON_CONTROL,
        "data-version-control",
        "5yzdn1jhn60588yu7iqnu8x1r",
    ),
    (
        COMMON_CONTROL,
        "data-integrity-and-non-repudiation",
        "dvee4q3r972gq3dj8tt4r4c42",
    ),
    // The two common controls the library publishes under the `data-lifecycle-management`
    // objective, which it publishes as "Data retention and disposal".
    (
        COMMON_CONTROL,
        "data-retention-and-records-management-policies",
        "cka0tukunopu3vqts04wqfq2z",
    ),
    (
        COMMON_CONTROL,
        "secure-disposal-of-data",
        "2x8lnap9dmj8q5mw1d7eig0d1",
    ),
    // Published under the `code-review-and-testing` objective, whose whole set this crate
    // does not record: the catalog publishes "Development testing" under this identifier, so
    // the entry this table already held under that name is served under it, rather than
    // under the minted fallback a client cannot resolve.
    (
        COMMON_CONTROL,
        "development-testing",
        "blplx8cx7l3qy5jd6eryax5e7",
    ),
    // The five common controls published under the `crisis-and-emergency-management`
    // objective: the first three under the library's own names, the last two under the
    // remaining identifiers it publishes for this objective.
    (
        COMMON_CONTROL,
        "emergency-planning",
        "7s3t061xlrf2pg0ku4uc9ies2",
    ),
    (
        COMMON_CONTROL,
        "emergency-communications-systems",
        "v4vb6zir7567vnkcna9ioze",
    ),
    (
        COMMON_CONTROL,
        "emergency-training",
        "djyqf4shcydocdojrlplpu7jj",
    ),
    (
        COMMON_CONTROL,
        "emergency-contact-maintenance",
        "4jj2lwgcq96fupk1uakercj4k",
    ),
    (
        COMMON_CONTROL,
        "emergency-evacuation-and-standby-operation",
        "f23qb01nmegwilcco67p4dv7k",
    ),
    // The three common controls published under the `disaster-recovery` objective.
    (
        COMMON_CONTROL,
        "disaster-recovery-and-planning",
        "44eolncpedpd3w78z60ick63v",
    ),
    (
        COMMON_CONTROL,
        "high-availability-architecture",
        "23cq38u90eg87yoc8ctsc25qv",
    ),
    (
        COMMON_CONTROL,
        "fault-tolerance-and-redundancy",
        "dchokxd0zjgz3nmih9mal12jw",
    ),
    // The three common controls published under the `business-continuity` objective.
    (
        COMMON_CONTROL,
        "business-continuity-and-planning",
        "3rcyajov1qp7dmyuxhty4la9z",
    ),
    (
        COMMON_CONTROL,
        "business-impact-analysis",
        "4ac15bmhrj54hzbgrl8dq36go",
    ),
    (
        COMMON_CONTROL,
        "backup-and-recovery-procedures",
        "5nzyjix1vm9734750ghlfxew7",
    ),
];

/// The resource segment a domain's ARN carries, as the modeled `DomainArn` pattern
/// spells it.
pub(super) const DOMAIN: &str = "domain";
/// The resource segment an objective's ARN carries, as the modeled `ObjectiveArn`
/// pattern spells it.
pub(super) const OBJECTIVE: &str = "objective";
/// The resource segment a common control's ARN carries, as the modeled
/// `CommonControlArn` pattern spells it.
pub(super) const COMMON_CONTROL: &str = "common-control";

/// The opaque identifier the catalog publishes for the entry of `kind` that `slug` names,
/// or `None` when this module records none for it.
pub(super) fn published_catalog_identifier(kind: &str, slug: &str) -> Option<&'static str> {
    PUBLISHED_CATALOG_IDENTIFIERS
        .iter()
        .find(|(entry_kind, entry_slug, _)| *entry_kind == kind && *entry_slug == slug)
        .map(|(_, _, identifier)| *identifier)
}

/// Does the published ontology hold an entry of `kind` named by `slug`?
///
/// What the seed checks every recorded published identifier against, so a slug this
/// module renames cannot leave its entry served under a minted identifier unnoticed.
pub(super) fn publishes(kind: &str, slug: &str) -> bool {
    PUBLISHED_ONTOLOGY.iter().any(
        |(domain_slug, _, _, objectives)| match kind {
            DOMAIN => *domain_slug == slug,
            OBJECTIVE => objectives
                .iter()
                .any(|(objective_slug, _, _, _)| *objective_slug == slug),
            COMMON_CONTROL => objectives.iter().any(|(_, _, _, common_controls)| {
                common_controls
                    .iter()
                    .any(|(control_slug, _, _)| *control_slug == slug)
            }),
            _ => false,
        },
    )
}

/// Every recorded published identifier names an entry of the kind it is recorded for.
pub(super) fn every_published_identifier_names_an_entry() -> bool {
    PUBLISHED_CATALOG_IDENTIFIERS
        .iter()
        .all(|(kind, slug, _)| publishes(kind, slug))
}

/// Every domain this table publishes is named in [`PUBLISHED_CATALOG_IDENTIFIERS`], so
/// none is served under an identifier this project derived.
///
/// A recorded `ListDomains` page carries the whole published domain set, so the published
/// domain ARNs are known in full: a domain whose identifier is not recorded here is one
/// the library does not publish, and serving it would hand a client a domain ARN that
/// resolves to nothing — and make the objectives and common controls under it reachable
/// only through that ARN. The seed and the ontology suite both read this.
pub(super) fn every_domain_has_a_published_identifier() -> bool {
    PUBLISHED_ONTOLOGY
        .iter()
        .all(|(slug, _, _, _)| published_catalog_identifier(DOMAIN, slug).is_some())
}
