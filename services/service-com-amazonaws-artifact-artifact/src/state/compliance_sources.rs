// SPDX-License-Identifier: CC0-1.0

//! The PUBLISHED compliance material this service answers a compliance inquiry out of: one
//! row per document AWS publishes about its compliance posture, carrying the locator that
//! document is published under and the passages of it this emulator holds.
//!
//! A compliance inquiry asks a question about compliance, and an answer to it has to be
//! quoted from somewhere a reader can go and check. That is what this corpus is: a cited
//! source is one of these documents, the quoted passage is a passage this corpus holds for
//! it, and the citation's link is the locator the SAME document is published under — so a
//! citation's three members describe one source and following its link leads to the material
//! its content was quoted from ([`super::QueryCitation`]).
//!
//! It is deliberately NOT the report catalog ([`super::Report`]). A catalog report is served
//! to an entitled account through this API under a term document — it is not published at a
//! locator anyone can follow — so a citation of it could only carry a page it is not the
//! document of, which is what makes a programme landing page the wrong link for a passage
//! quoted out of a report's description. The catalog answers `ListReports`,
//! `GetReportMetadata` and `GetReport`; the material below answers an inquiry.
//!
//! # What may be in the corpus
//!
//! A row is a document AWS PUBLISHES: the title it is published under, the URL it is
//! published at, and the passages of its text this emulator quotes. The corpus this
//! emulator is checked against discloses one such source with its passages verbatim — the
//! services-spotlight article the recorded answer about Amazon S3's compliance programmes is
//! quoted from — and the remaining rows are the AWS compliance pages that state the matter
//! each one covers, written as the published document states it, in the same register as
//! the published report descriptions in [`super::programme_reports`]. They are of three
//! kinds: the material about ONE AWS service's compliance posture (that article, and the
//! compliance-validation section each service publishes in its own user guide), the
//! programme-, framework- and jurisdiction-level pages, and the pages about the service this
//! API itself is. Nothing here is
//! derived from a request: the corpus is service-owned, never written, and the same for
//! every account, which is what lets an answer be produced once when a query is submitted
//! and reported unchanged thereafter.
//!
//! No document understanding runs here, and no passage is invented for a query: what a query
//! is answered with is the passages of this corpus its own terms were found in
//! ([`super::answer_from_sources`]), and a query the corpus holds nothing bearing on is
//! answered with nothing at all.

/// One published compliance document, before it becomes a [`ComplianceSource`].
pub(super) struct SeedSource {
    /// The title the document is published under.
    ///
    /// Searched beside the subject and the passages, so a query naming the document by name
    /// finds it. A CITATION of the document names it by the locator it is published at
    /// ([`link`](Self::link)), which is the handle a published document is identified by.
    title: &'static str,
    /// Where the document is published — the locator a citation of it carries in BOTH the
    /// member that names its source (`Citation$sourceLabel`, "Label identifying the
    /// compliance source") and the one that links to it (`Citation$sourceLink`, "Link to the
    /// compliance source"): a published document is identified by the locator it is
    /// published at.
    ///
    /// Reported as published: `ShortStringAttribute`'s `@pattern` bounds what a REQUEST may
    /// send, and a published locator carries the punctuation its publisher wrote it with.
    link: &'static str,
    /// What the document is ABOUT, as its publisher presents it: the subject matter and the
    /// programmes or services it covers.
    ///
    /// Searched beside each passage, so a query naming the subject of a document finds the
    /// passages of that document rather than only the passage that happens to repeat the
    /// subject's words.
    subject: &'static str,
    /// The passages of the document's published text this emulator holds, in the order the
    /// document states them.
    ///
    /// A passage is the unit a citation quotes: it is reported WHOLE
    /// ([`super::answer_from_sources`]), because it is a published statement about the
    /// subject and a window cut into the middle of one would quote the source as saying
    /// something it does not.
    passages: &'static [&'static str],
}

/// The published compliance material this emulator holds.
///
/// The rows differ along what the answer plane generalises over: the kind of document (a
/// service-level article, a service's own compliance-validation documentation, a product
/// page, a framework description, a programme FAQ, a jurisdiction's assessment), how many
/// passages one source publishes, and whether it is about one AWS service, one compliance
/// programme or the shared model under which every programme is assessed.
pub(super) const SOURCES: &[SeedSource] = &[
    SeedSource {
        // The source the corpus this emulator is checked against discloses, with the
        // passages it discloses for it: an AWS industries article stating which compliance
        // programmes cover one AWS service and how its reports are obtained.
        title: "FSI Services Spotlight: Featuring Amazon Simple Storage Service (Amazon S3)",
        link: "https://aws.amazon.com/blogs/industries/fsi-services-spotlight-featuring-amazon-simple-storage-service-amazon-s3/",
        subject: "Amazon S3 Amazon Simple Storage Service object storage compliance programs \
                  financial services industry",
        passages: &[
            "Amazon S3 is an AWS managed service, and third-party auditors regularly assess \
             the security and compliance of it as part of multiple AWS compliance programs.",
            "Amazon S3 is in the scope of the following compliance programs. SOC 1,2,3; PCI; \
             ISO/IEC 27001:2013, 27017:2015, 27018:2019, 27701:2019, 22301:2019, 9001:2015 \
             and CSA STAR CCM v4.0; ISMAP; FedRAMP; DoD CC SRG; HIPAA; IRAP; MTCS; C5; \
             K-ISMS; ENS High; OSPAR; HITRUST CSF; FINMA; GSMA; PiTuKri; CCCS MEDIUM; GNS \
             National Restricted Certification; IAR (United Arab Emirates Information \
             Assurance Regulation)",
            "You can obtain corresponding compliance reports under an AWS non-disclosure \
             agreement (NDA) through AWS Artifact.",
            "The security and compliance of Amazon S3 is assessed by third-party auditors as \
             part of multiple AWS compliance programs, including the following: System and \
             Organization Controls (SOC); Payment Card Industry Data Security Standard (PCI \
             DSS); Federal Risk and Authorization Management Program (FedRAMP); Health \
             Insurance Portability and Accountability Act (HIPAA); and the Information \
             Security Registered Assessors Program (IRAP).",
        ],
    },
    // The compliance-validation section each AWS service publishes in its own user guide:
    // the document that states, for ONE service, which programmes its security and
    // compliance is assessed under and how its audit reports are obtained. A compliance
    // inquiry about a service is answered out of that service's own published material, so
    // the corpus holds this class beside the programme-level pages below.
    SeedSource {
        title: "Compliance validation for Amazon S3",
        link: "https://docs.aws.amazon.com/AmazonS3/latest/userguide/compliance-validation.html",
        subject: "Amazon S3 compliance validation third-party auditors compliance programs \
                  object storage",
        passages: &[
            "The security and compliance of Amazon S3 is assessed by third-party auditors as \
             part of multiple AWS compliance programs, including the following: System and \
             Organization Controls (SOC); Payment Card Industry Data Security Standard (PCI \
             DSS); Federal Risk and Authorization Management Program (FedRAMP); and the \
             Health Insurance Portability and Accountability Act (HIPAA).",
            "To learn whether Amazon S3 is in the scope of a given compliance program, see \
             the AWS services in scope by compliance program page, and obtain the audit \
             reports covering it through AWS Artifact.",
        ],
    },
    SeedSource {
        title: "Compliance validation for Amazon EC2",
        link: "https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/compliance-validation.html",
        subject: "Amazon EC2 compliance validation third-party auditors compliance programs \
                  elastic compute cloud instances",
        passages: &[
            "The security and compliance of Amazon EC2 is assessed by third-party auditors \
             as part of multiple AWS compliance programs, including the following: System and \
             Organization Controls (SOC); Payment Card Industry Data Security Standard (PCI \
             DSS); and the Federal Risk and Authorization Management Program (FedRAMP).",
            "Your scope of the shared responsibility model when using Amazon EC2 is \
             determined by the sensitivity of your data, your organization's compliance \
             objectives, and the applicable laws and regulations.",
        ],
    },
    SeedSource {
        title: "Compliance validation for Amazon RDS",
        link: "https://docs.aws.amazon.com/AmazonRDS/latest/UserGuide/compliance-validation.html",
        subject: "Amazon RDS compliance validation third-party auditors compliance programs \
                  relational database service",
        passages: &[
            "The security and compliance of Amazon RDS is assessed by third-party auditors as \
             part of multiple AWS compliance programs, including the following: System and \
             Organization Controls (SOC); Payment Card Industry Data Security Standard (PCI \
             DSS); and the Health Insurance Portability and Accountability Act (HIPAA).",
            "The audit reports covering Amazon RDS are obtained through AWS Artifact, where \
             they are made available under an AWS non-disclosure agreement.",
        ],
    },
    SeedSource {
        title: "AWS Artifact",
        link: "https://aws.amazon.com/artifact/",
        subject: "AWS Artifact compliance reports online agreements on-demand access audit \
                  evidence",
        passages: &[
            "AWS Artifact is your go-to, central resource for compliance-related information \
             that matters to you. It provides on-demand access to AWS security and compliance \
             reports and select online agreements.",
            "Reports available in AWS Artifact include Service Organization Control (SOC) \
             reports, Payment Card Industry (PCI) reports, and certifications from \
             accreditation bodies across geographies and compliance verticals that validate \
             the implementation and operating effectiveness of AWS security controls.",
        ],
    },
    SeedSource {
        title: "Shared Responsibility Model",
        link: "https://aws.amazon.com/compliance/shared-responsibility-model/",
        subject: "shared responsibility model security of the cloud security in the cloud \
                  customer responsibility AWS responsibility",
        passages: &[
            "Security and Compliance is a shared responsibility between AWS and the customer.",
            "AWS is responsible for protecting the infrastructure that runs all of the \
             services offered in the AWS Cloud.",
            "Customer responsibility will be determined by the AWS Cloud services that a \
             customer selects, and the amount of configuration work the customer must perform \
             as part of their security responsibilities.",
        ],
    },
    SeedSource {
        title: "AWS Compliance Programs",
        link: "https://aws.amazon.com/compliance/programs/",
        subject: "AWS compliance programs certifications attestations laws regulations privacy \
                  alignments frameworks",
        passages: &[
            "AWS compliance programs help customers understand the controls in place at AWS to \
             maintain security and data protection in the cloud.",
            "The compliance programs AWS takes part in are grouped as certifications and \
             attestations, laws, regulations and privacy, and alignments and frameworks.",
        ],
    },
    SeedSource {
        title: "AWS Services in Scope by Compliance Program",
        link: "https://aws.amazon.com/compliance/services-in-scope/",
        subject: "AWS services in scope by compliance program service scope certification \
                  attestation coverage",
        passages: &[
            "The AWS services in scope page states, for each AWS compliance program, the AWS \
             services that have been assessed as in scope for that program.",
            "A service is added to the page once an assessment covering it has been completed, \
             so the scope of a program grows as further services are assessed.",
        ],
    },
    SeedSource {
        title: "AWS SOC Compliance",
        link: "https://aws.amazon.com/compliance/soc-faqs/",
        subject: "System and Organization Controls SOC 1 SOC 2 SOC 3 reports independent \
                  examination controls",
        passages: &[
            "AWS System and Organization Controls (SOC) reports are independent third-party \
             examination reports that demonstrate how AWS achieves key compliance controls and \
             objectives.",
            "The AWS SOC 1 and SOC 2 reports are available to customers through AWS Artifact, \
             and the SOC 3 report is a publicly available summary of the AWS SOC 2 report.",
        ],
    },
    SeedSource {
        title: "AWS ISO/IEC 27001 Compliance",
        link: "https://aws.amazon.com/compliance/iso-27001-faqs/",
        subject: "ISO IEC 27001 information security management standard certification \
                  accredited certification body",
        passages: &[
            "ISO/IEC 27001 is a security management standard that specifies security management \
             best practices and comprehensive security controls.",
            "The AWS ISO/IEC 27001 certification covers the AWS infrastructure, data centers \
             and the services assessed as in scope, and the certificate is available to \
             customers through AWS Artifact.",
        ],
    },
    SeedSource {
        title: "AWS PCI DSS Compliance",
        link: "https://aws.amazon.com/compliance/pci-dss-level-1-faqs/",
        subject: "Payment Card Industry Data Security Standard PCI DSS cardholder data level 1 \
                  service provider",
        passages: &[
            "AWS is certified as a PCI DSS Level 1 Service Provider, the highest level of \
             assessment available under the Payment Card Industry Data Security Standard.",
            "The AWS PCI DSS Attestation of Compliance and the Responsibility Summary are \
             available to customers through AWS Artifact.",
        ],
    },
    SeedSource {
        title: "FedRAMP",
        link: "https://aws.amazon.com/compliance/fedramp/",
        subject: "Federal Risk and Authorization Management Program FedRAMP United States \
                  government cloud authorization",
        passages: &[
            "The Federal Risk and Authorization Management Program (FedRAMP) is a US \
             government-wide program that delivers a standard approach to the security \
             assessment, authorization, and continuous monitoring for cloud products and \
             services.",
            "AWS Regions authorized under FedRAMP carry authorizations granted by a federal \
             agency or by the FedRAMP Joint Authorization Board, and the security packages are \
             made available to agency customers.",
        ],
    },
    SeedSource {
        title: "HIPAA Compliance",
        link: "https://aws.amazon.com/compliance/hipaa-compliance/",
        subject: "Health Insurance Portability and Accountability Act HIPAA protected health \
                  information business associate addendum",
        passages: &[
            "AWS enables covered entities and their business associates subject to the US \
             Health Insurance Portability and Accountability Act (HIPAA) to use the secure AWS \
             environment to process, maintain and store protected health information.",
            "A customer that processes protected health information on AWS accepts the AWS \
             Business Associate Addendum, which is one of the agreements offered through AWS \
             Artifact.",
        ],
    },
    SeedSource {
        // The published page of the jurisdiction's assessment the report catalog also
        // publishes a document for: the page is the published source, and the report is the
        // document served through this API.
        title: "United Arab Emirates Information Assurance Regulation",
        link: "https://aws.amazon.com/compliance/uae-iar/",
        subject: "United Arab Emirates UAE Information Assurance Regulation IAR TDRA \
                  independent compliance assessment",
        passages: &[
            "The United Arab Emirates (UAE) Information Assurance Regulation (IAR) states the \
             information assurance requirements a service provider in the UAE is assessed \
             against.",
            "AWS has completed an independent third-party assessment against the UAE \
             Information Assurance Regulation, and the resulting compliance assessment report \
             is available to customers through AWS Artifact.",
        ],
    },
    SeedSource {
        title: "Accessibility at AWS",
        link: "https://aws.amazon.com/accessibility/",
        subject: "accessibility conformance report ACR VPAT Voluntary Product Accessibility \
                  Template Section 508 WCAG",
        passages: &[
            "An Accessibility Conformance Report (ACR) states how an AWS service conforms to \
             the accessibility standards a Voluntary Product Accessibility Template (VPAT) \
             covers.",
            "The Accessibility Conformance Reports AWS publishes for its services are \
             available to customers through AWS Artifact.",
        ],
    },
];

/// One published compliance source as the answer plane reads it.
///
/// Built from [`SOURCES`] once, so the retrieval scans the corpus without re-deriving it per
/// query, and every answer is produced over the same material whatever order the calls
/// arrive in.
#[derive(Debug, Clone)]
pub struct ComplianceSource {
    /// The title the document is published under, searched so a query naming the document
    /// finds it.
    pub title: String,
    /// Where it is published — the locator a citation of it names it by, in both
    /// `sourceLabel` and `sourceLink`.
    pub link: String,
    /// What the document is about, searched beside each passage.
    pub subject: String,
    /// The passages of its published text this emulator quotes, in the document's own order.
    pub passages: Vec<String>,
}

/// The published compliance material this service retrieves an answer over.
///
/// The one place the corpus is stated, so the answer producer, a reader of a citation and
/// this crate's own tests all name the same material: a citation's label, its quoted passage
/// and its link are all read off ONE of these rows, the label and the link both carrying the
/// locator the row is published at.
pub fn published_compliance_sources() -> Vec<ComplianceSource> {
    SOURCES
        .iter()
        .map(|source| ComplianceSource {
            title: source.title.to_string(),
            link: source.link.to_string(),
            subject: source.subject.to_string(),
            passages: source
                .passages
                .iter()
                .map(|passage| (*passage).to_string())
                .collect(),
        })
        .collect()
}
