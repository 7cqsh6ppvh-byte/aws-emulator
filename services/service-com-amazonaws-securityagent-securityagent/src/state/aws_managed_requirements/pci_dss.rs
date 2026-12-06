// SPDX-License-Identifier: CC0-1.0

//! The requirement content the PCI DSS pack ships with: the workload requirements the pack
//! derives from PCI DSS v4.0.1, one table entry per requirement the pack defines, with the
//! standard's requirement GROUP as the entry's `domain`.
//!
//! Each `description` is the requirement's published statement — what must be in place and
//! what the design has to demonstrate — because an assessment driven from this pack is read
//! from `description`, and a summary line in place of the control statement would pass a
//! scope it never checked.
//!
//! WHICH TEXT IS WHICH: the pack's requirement NAMES and the count of them are recorded —
//! they are what a fresh account's `ListSecurityRequirements` reports for this pack. Where
//! the corpus states a statement's wording, it is written here VERBATIM, as the whole
//! string (the account-data classification, anti-malware, anti-phishing,
//! application-and-system-account and audit-log-protection requirements below), and where
//! it quotes a statement's opening only, that opening is verbatim and the clauses after it
//! continue in this pack's voice (no statement of this pack is quoted that way any longer).
//! The statements the corpus has not quoted are written in this pack's published voice — a
//! should-statement about what the workload, its components or its accounts have to do,
//! opening "Workloads that ... should ...", "Workload system components should ..." or "The
//! workload should ...", the enumerated specifics it includes, and the clauses stating what
//! the architecture and the design should enforce, ensure or show — because that is the form
//! every quoted statement of this pack is published in, rather than the standard's own
//! control language. The `domain`, `evaluation` and `remediation` beside each statement are
//! written to the published structure of the requirement group the entry belongs to, not
//! recorded. A later recording of the exact wording replaces what is here rather than
//! being judged equal to it.

use super::AwsManagedRequirement;

/// The requirements the PCI DSS pack ships with, complete: the fifty requirements the pack
/// defines, in name order.
pub const PCI_DSS_PACK_REQUIREMENTS: [AwsManagedRequirement; 50] = [
    AwsManagedRequirement {
        name: "account-data-classification-and-retention-controls",
        description: "Workloads that store, process, or transmit payment account data \
                      should clearly identify and classify cardholder data (CHD) \
                      elements—including PAN, cardholder name, expiration date, and \
                      service code—and sensitive authentication data (SAD) \
                      elements—including full track data, card verification codes, and \
                      PINs/PIN blocks. The architecture should enforce that SAD is never \
                      retained after transaction authorization, even in encrypted form. \
                      PAN, if stored post-authorization, should be rendered unreadable \
                      through cryptographic means or equivalent protection. Third-party \
                      services handling account data on behalf of the workload should be \
                      subject to documented accountability for data protection.",
        domain: "ProtectAccountData",
        evaluation: "Check that stored account data is classified into CHD and SAD \
                     elements, that no SAD persists after authorization, that stored PANs \
                     are unreadable, and that the retention process deletes what is no \
                     longer needed.",
        remediation: Some(
            "Classify every store holding account data, remove sensitive authentication \
             data once authorization completes, render stored PANs unreadable, and run \
             the deletion the retention policy requires.",
        ),
    },
    AwsManagedRequirement {
        name: "anti-malware-protection-for-workload-components",
        description: "Workload system components should be protected against malicious \
                      software through deployment of anti-malware capabilities that \
                      detect, block, or contain known malware types. The solution should \
                      provide real-time or continuous protection, maintain current threat \
                      definitions via automatic updates, and generate audit logs. \
                      Components assessed as not susceptible to malware (e.g., certain \
                      serverless functions or hardened containers) should be documented \
                      with periodic re-evaluation of that determination.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that components susceptible to malware run an anti-malware \
                     capability giving real-time or continuous protection, that its threat \
                     definitions update automatically, that it generates audit logs, and \
                     that every component assessed as not susceptible carries a documented \
                     and periodically re-evaluated determination.",
        remediation: Some(
            "Deploy anti-malware capabilities that detect, block or contain known malware \
             on the components susceptible to it, keep their threat definitions updated \
             automatically, retain the audit logs they generate, and document and \
             re-evaluate each component assessed as not susceptible.",
        ),
    },
    AwsManagedRequirement {
        name: "anti-phishing-controls-for-workload-communications",
        description: "The workload should implement technical and automated mechanisms to \
                      detect and protect against phishing attacks targeting personnel who \
                      access in-scope system components. This includes anti-spoofing \
                      controls for workload-owned domains and automated filtering or \
                      inspection of inbound communications. A combination of approaches is \
                      recommended to reduce reliance on human judgment for identifying \
                      malicious communications.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that anti-spoofing controls cover the workload's own domains, \
                     that inbound communications are filtered or inspected automatically, \
                     and that the mechanisms combined do not leave the identification of a \
                     malicious communication to human judgment alone.",
        remediation: Some(
            "Deploy anti-spoofing controls for the workload's domains together with \
             automated filtering or inspection of inbound communications, combining \
             approaches so that identifying a malicious communication does not rely on \
             human judgment.",
        ),
    },
    AwsManagedRequirement {
        name: "application-and-system-account-security-management",
        description: "Application and system accounts should be strictly managed to ensure \
                      they are used only for their intended purpose and are not susceptible \
                      to misuse. These accounts pose elevated security risk due to their \
                      privileged access (e.g., programmatic database access) and should be \
                      designed to prevent interactive login where possible, avoid \
                      hard-coded credentials, and protect authentication factors against \
                      compromise through rotation and complexity requirements.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that each application and system account is used only for its \
                     intended purpose, that interactive login is prevented where possible, \
                     that no credential is hard-coded, and that its authentication factors \
                     are protected by rotation and complexity requirements.",
        remediation: Some(
            "Scope every application and system account to its intended purpose, prevent \
             interactive login where possible, move hard-coded credentials into a managed \
             store, and protect their authentication factors with rotation and complexity \
             requirements.",
        ),
    },
    AwsManagedRequirement {
        name: "audit-log-protection-integrity-and-retention",
        description: "Audit logs generated by the workload should be protected from \
                      unauthorized access, modification, and destruction to ensure their \
                      integrity and availability for security investigations. Logs should \
                      be centralized to tamper-resistant storage, monitored for integrity \
                      changes, and retained for a minimum of 12 months with at least three \
                      months immediately accessible for analysis. This ensures that even \
                      if a workload component is compromised, the audit trail remains \
                      intact and useful for forensic investigation.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that audit logs are centralized to tamper-resistant storage, \
                     that their integrity is monitored for change, and that they are \
                     retained for at least 12 months with at least three months \
                     immediately accessible for analysis.",
        remediation: Some(
            "Centralize audit logs to storage the logged components cannot modify, monitor \
             them for integrity changes, and retain them for a minimum of 12 months, \
             keeping at least the most recent three months immediately accessible.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-audit-log-review-and-anomaly-detection",
        description: "Workloads should be designed so that audit logs are reviewed by \
                      automated mechanisms rather than only by hand, so that anomalies and \
                      suspicious activity are surfaced promptly. The architecture should \
                      state which log sources are reviewed automatically, the activity the \
                      review looks for, and how often it runs. The design should ensure \
                      that a finding is escalated to a person for action.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that log sources are reviewed by an automated mechanism on a \
                     stated frequency and that its findings are escalated to a person.",
        remediation: Some(
            "Put the audit log sources under automated review, define the activity it \
             looks for, and route its findings to an owner.",
        ),
    },
    AwsManagedRequirement {
        name: "cardholder-data-encryption-scope-isolation",
        description: "Workloads that render account data unreadable through cryptography \
                      should demonstrate that the scope the cryptography covers is \
                      complete and isolated from the keys that would reverse it. The \
                      architecture should identify every location account data is stored, \
                      the cryptography applied to each, and the separation between the \
                      stored ciphertext and the key management function. The design should \
                      ensure that compromising the data store does not also yield the \
                      means to decrypt it.",
        domain: "ProtectAccountData",
        evaluation: "Check that every store of account data is covered by cryptography and \
                     that the keys reversing it are held under a separate access path \
                     from the data.",
        remediation: Some(
            "Encrypt every store of account data and move the keys to a key management \
             service whose access path is separate from the data store's.",
        ),
    },
    AwsManagedRequirement {
        name: "cde-network-segmentation-and-scope-minimization",
        description: "Workloads that operate a cardholder data environment should segment \
                      it from the rest of the network so that its assessment scope is as \
                      small as it can be. The architecture should document the \
                      segmentation controls, the systems inside the resulting boundary, \
                      and the systems that connect to it. The design should ensure that \
                      validation confirms systems outside the boundary cannot reach the \
                      environment.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that the segmentation controls and the systems inside and \
                     connected to the boundary are documented, and that the isolation of \
                     out-of-scope systems is validated.",
        remediation: Some(
            "Segment the cardholder data environment, document what is inside and \
             connected to it, and validate that out-of-scope systems cannot reach it.",
        ),
    },
    AwsManagedRequirement {
        name: "cde-network-segmentation-and-traffic-control",
        description: "Workloads that operate a cardholder data environment should control \
                      the traffic crossing its boundary explicitly in both directions. The \
                      architecture should document the permitted flows with their business \
                      justification and show that inbound and outbound traffic is \
                      restricted to those flows and denied by default. The design should \
                      ensure that the rule sets are reviewed and kept in line with the \
                      documented flows.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that inbound and outbound traffic at the boundary is limited to \
                     documented, justified flows, that the default is deny, and that the \
                     rules are reviewed against the documentation.",
        remediation: Some(
            "Restrict traffic at the boundary to the documented flows in both directions, \
             default the rest to deny, and review the rule sets against the \
             documentation.",
        ),
    },
    AwsManagedRequirement {
        name: "cde-scope-documentation-and-data-flow-validation",
        description: "Workloads that operate a cardholder data environment should \
                      document its scope and validate that scope against how account data \
                      actually flows. The architecture should record the people, \
                      processes, and technology in scope and the account data flows \
                      between them. The design should ensure that periodic validation \
                      confirms no undocumented flow or store exists.",
        domain: "InformationSecurityPolicy",
        evaluation: "Check that the scope record covers people, processes and technology \
                     with their account data flows, and that a periodic validation looks \
                     for undocumented flows and stores.",
        remediation: Some(
            "Document the scope and its account data flows, and run a periodic validation \
             that searches for flows and stores the documentation does not name.",
        ),
    },
    AwsManagedRequirement {
        name: "comprehensive-audit-logging-for-sensitive-data-access",
        description: "Workloads that hold payment account data should produce an audit \
                      record of all access to system components and to that data \
                      sufficient to reconstruct who did what. The architecture should \
                      state the events it records. The design should ensure that each \
                      record identifies the user or process, the type of event, the date \
                      and time, whether it succeeded, its origin, and the data or \
                      component affected.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that access to components and account data is logged and that \
                     each record carries the identity, event type, timestamp, outcome, \
                     origin and affected resource.",
        remediation: Some(
            "Log every access to system components and account data with the identity, \
             event type, timestamp, outcome, origin and affected resource.",
        ),
    },
    AwsManagedRequirement {
        name: "continuous-security-control-monitoring-and-failure-response",
        description: "Workloads should be designed so that their critical security \
                      controls are monitored and the failure of one is detected and \
                      answered promptly. The architecture should list the controls under \
                      monitoring, how a failure of each is detected, and who is alerted. \
                      The design should ensure that a failed control is restored, its \
                      cause identified, and the exposure that occurred in the interim \
                      recorded.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that critical controls are monitored for failure, that failures \
                     alert an owner, and that the response records the cause and the \
                     exposure during the outage.",
        remediation: Some(
            "Monitor each critical control for failure, alert an owner when one fails, and \
             record the cause and the exposure until it is restored.",
        ),
    },
    AwsManagedRequirement {
        name: "cryptographic-agility-and-technology-lifecycle-risk",
        description: "Workloads should be designed to change the cryptography they rely \
                      on before that cryptography becomes untrusted. The architecture \
                      should inventory the algorithms, key sizes, protocols, and \
                      certificate authorities in use and track industry guidance and \
                      vendor support for each. The design should show that a primitive can \
                      be replaced without redesigning the components that depend on it.",
        domain: "ProtectAccountData",
        evaluation: "Check that the cryptography in use is inventoried and tracked against \
                     current guidance, and that a primitive can be replaced without \
                     redesigning its dependants.",
        remediation: Some(
            "Inventory the cryptography in use, track it against current guidance, and \
             isolate it behind an interface so a primitive can be replaced.",
        ),
    },
    AwsManagedRequirement {
        name: "cryptographic-key-management-for-stored-account-data",
        description: "Workloads that protect stored account data with cryptography should \
                      manage the keys over their whole lifecycle with strict access \
                      control. The architecture should state how keys are generated, \
                      distributed, stored, rotated, retired, and destroyed, and how \
                      key-encrypting keys are kept separate from the data keys they \
                      protect. The design should ensure that access to clear-text keys is \
                      limited to the fewest custodians necessary and that each custodian's \
                      responsibility is acknowledged.",
        domain: "ProtectAccountData",
        evaluation: "Check that the key lifecycle is defined end to end, that \
                     key-encrypting keys are stored apart from the data keys, and that \
                     clear-text key access is limited to acknowledged custodians.",
        remediation: Some(
            "Define the key lifecycle from generation to destruction, separate \
             key-encrypting keys from data keys, and limit clear-text key access to \
             acknowledged custodians.",
        ),
    },
    AwsManagedRequirement {
        name: "documented-security-control-rationale-and-objectives",
        description: "Workloads should be designed so that each security control they \
                      implement has a recorded objective and rationale, allowing a \
                      reviewer to judge whether it meets its intent. The architecture \
                      should state what each control is intended to achieve and how its \
                      effectiveness is measured. The design should ensure that each \
                      control produces the evidence that shows it is operating as \
                      intended.",
        domain: "InformationSecurityPolicy",
        evaluation: "Check that each control records its objective, its effectiveness \
                     measure and the evidence it produces.",
        remediation: Some(
            "Record the objective, the effectiveness measure and the evidence for every \
             control the workload implements.",
        ),
    },
    AwsManagedRequirement {
        name: "incident-response-and-recovery-workflow",
        description: "Workloads that handle payment account data should have an incident \
                      response and recovery workflow that is documented, assigned, and \
                      exercised. The architecture should state the roles and \
                      responsibilities, the notification and escalation path, the \
                      containment and eradication steps, and the recovery and verification \
                      steps. The design should ensure that a review feeds the result of \
                      each response back into the plan.",
        domain: "InformationSecurityPolicy",
        evaluation: "Check that the workflow names roles, notification and escalation, \
                     containment, recovery and verification steps, and that it is \
                     exercised and reviewed.",
        remediation: Some(
            "Document the incident response and recovery workflow with its roles and \
             steps, exercise it, and feed each review back into the plan.",
        ),
    },
    AwsManagedRequirement {
        name: "intrusion-detection-file-integrity-and-page-tamper",
        description: "Workloads should be designed to detect intrusion and the \
                      unauthorized modification of the components and the content they \
                      serve. The architecture should show network intrusion detection or \
                      prevention at the points traffic enters, change detection on \
                      critical files and configuration, and detection of unauthorized \
                      modification of the content delivered to a user's browser. The \
                      design should ensure that each detection is routed to an owner for \
                      action.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that intrusion detection covers the entry points, that critical \
                     file and configuration changes are detected, that payment page \
                     tampering is detected, and that each detection reaches an owner.",
        remediation: Some(
            "Deploy intrusion detection at the traffic entry points, change detection on \
             critical files, and tamper detection on delivered content, and route the \
             alerts to an owner.",
        ),
    },
    AwsManagedRequirement {
        name: "least-privilege-access-control-with-default-deny",
        description: "Workloads that hold payment account data should grant access to \
                      system components and to that data on least privilege, from a \
                      default-deny position. The architecture should define access by role \
                      and business need, grant only the privileges that role exercises, \
                      and deny everything not explicitly allowed. The design should show \
                      the approval each grant required and the review that confirms it is \
                      still needed.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that access is defined per role from business need, that \
                     anything not allowed is denied, and that each grant carries an \
                     approval and a periodic review.",
        remediation: Some(
            "Define access per role from business need, default the rest to deny, and \
             record the approval and the review of every grant.",
        ),
    },
    AwsManagedRequirement {
        name: "mfa-for-cardholder-data-environment-access",
        description: "Workloads that operate a cardholder data environment should require \
                      more than one authentication factor for all access into it. The \
                      architecture should show multi-factor authentication for \
                      administrative access, for remote access from outside the network, \
                      and for personnel access into the environment. The design should \
                      ensure that the factors are independent of each other and that the \
                      mechanism resists replay.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that administrative, remote and personnel access into the \
                     environment all require independent factors and that the mechanism \
                     resists replay.",
        remediation: Some(
            "Require multi-factor authentication on every path into the cardholder data \
             environment, with independent factors and replay-resistant verification.",
        ),
    },
    AwsManagedRequirement {
        name: "multi-tenant-isolation-and-per-tenant-security",
        description: "Workloads that serve multiple tenants should isolate each tenant's \
                      data and processes from the others and allow each to be assessed on \
                      its own. The architecture should state the isolation boundary and the \
                      mechanisms enforcing it at the compute, network, storage, and \
                      identity layers. The design should ensure that a tenant can obtain \
                      evidence about its own environment without reaching another \
                      tenant's.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that the tenant isolation boundary is enforced at every layer \
                     and that a tenant can obtain evidence about its own environment \
                     only.",
        remediation: Some(
            "Enforce the tenant boundary at the compute, network, storage and identity \
             layers, and scope each tenant's evidence to its own environment.",
        ),
    },
    AwsManagedRequirement {
        name: "network-architecture-and-data-flow-documentation",
        description: "Workloads that store, process, or transmit payment account data \
                      should maintain current diagrams of their network architecture and \
                      of every account data flow. The architecture should show all \
                      connections between the cardholder data environment and other \
                      networks and identify each system in scope. The design should ensure \
                      that the diagrams are reviewed and updated when the environment \
                      changes.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that network and data flow diagrams exist, cover every \
                     connection into the environment, and are updated when it changes.",
        remediation: Some(
            "Produce network and account data flow diagrams covering every connection into \
             the environment, and update them with each change.",
        ),
    },
    AwsManagedRequirement {
        name: "network-config-security-and-internal-address-protection",
        description: "Workloads should be designed so that their network configuration is \
                      secured and their internal addressing is not disclosed to untrusted \
                      networks. The architecture should show that configuration files and \
                      rule sets are protected and change controlled and that internal \
                      addresses and routing information are not published to untrusted \
                      parties. The design should ensure that any disclosure that is \
                      authorized is documented.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that network configuration is access controlled and change \
                     controlled, and that internal addressing is not disclosed to \
                     untrusted networks without documented authorization.",
        remediation: Some(
            "Protect and change-control the network configuration, and stop internal \
             addressing and routing information reaching untrusted networks.",
        ),
    },
    AwsManagedRequirement {
        name: "network-security-controls-for-traffic-segmentation",
        description: "Workloads should be designed so that network security controls \
                      separate trusted from untrusted networks and restrict the traffic \
                      between segments to what is required. The architecture should \
                      document the segments, the controls between them, and the permitted \
                      ports, protocols, and directions with their justification. The design \
                      should ensure that those rules are reviewed periodically.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that segments are separated by a control whose permitted ports, \
                     protocols and directions are documented, justified and reviewed.",
        remediation: Some(
            "Place a network security control between each pair of segments and restrict \
             it to the documented, justified ports and directions.",
        ),
    },
    AwsManagedRequirement {
        name: "pan-display-masking-and-storage-protection",
        description: "Workloads that display or store a primary account number should mask \
                      it when it is displayed and render it unreadable wherever it is \
                      stored. The architecture should state the maximum digits each role is \
                      permitted to see and the legitimate business need justifying any \
                      broader view. The design should specify the mechanism—strong one-way \
                      hashing with a salt, truncation, tokenization, or strong \
                      cryptography—that protects the stored value.",
        domain: "ProtectAccountData",
        evaluation: "Check that displayed PANs are masked to the digits each role may see \
                     and that stored PANs are hashed, truncated, tokenized or encrypted.",
        remediation: Some(
            "Mask displayed PANs to the digits each role needs and render stored PANs \
             unreadable by hashing, truncation, tokenization or strong cryptography.",
        ),
    },
    AwsManagedRequirement {
        name: "pci-dss-scope-documentation-and-change-impact-assessment",
        description: "Workloads subject to the standard should document the scope of the \
                      environment it applies to, confirm that scope periodically, and \
                      reassess it whenever it changes. The architecture should record the \
                      scoping decision and its basis. The design should ensure that a \
                      change to systems, data flows, or third parties triggers an \
                      assessment of its impact on the scope and on the controls inside \
                      it.",
        domain: "InformationSecurityPolicy",
        evaluation: "Check that the scope and its basis are recorded, confirmed \
                     periodically, and reassessed when systems, flows or third parties \
                     change.",
        remediation: Some(
            "Record the scope and its basis, confirm it periodically, and make a change to \
             systems, flows or third parties trigger a scope impact assessment.",
        ),
    },
    AwsManagedRequirement {
        name: "penetration-testing-readiness-and-remediation",
        description: "Workloads that handle payment account data should be penetration \
                      tested on a defined schedule and after significant change, with the \
                      findings remediated and retested. The architecture should state the \
                      scope and method of the test and the independence of the tester. The \
                      design should ensure that exploitable findings are corrected and \
                      that a retest confirms the correction.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that penetration tests run on schedule and after significant \
                     change by an independent tester, and that exploitable findings are \
                     corrected and retested.",
        remediation: Some(
            "Schedule independent penetration tests, repeat them after significant change, \
             and correct and retest every exploitable finding.",
        ),
    },
    AwsManagedRequirement {
        name: "poi-device-inventory-and-integrity-management",
        description: "Workloads that capture payment card data through devices people \
                      interact with physically should inventory those devices and protect \
                      them from tampering and substitution. The architecture should record \
                      each device with its location and serial number, the periodic \
                      inspection that detects tampering, and the training given to the \
                      personnel who perform it. The design should ensure that a device \
                      failing inspection triggers a defined response.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that interaction devices are inventoried with location and \
                     serial number, inspected periodically by trained personnel, and \
                     removed from service when they fail inspection.",
        remediation: Some(
            "Inventory the interaction devices, inspect them periodically for tampering \
             and substitution, train the inspectors, and act on a failed inspection.",
        ),
    },
    AwsManagedRequirement {
        name: "programmatic-access-control-for-cardholder-data-stores",
        description: "Workloads that hold account data in a store reached by code should \
                      mediate and restrict that programmatic access. The architecture \
                      should show that applications and services reach account data \
                      through controlled interfaces under their own identities and that \
                      direct or administrative query access is limited to the fewest \
                      identities necessary. The design should ensure that every such \
                      access is logged.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that programmatic access to account data goes through \
                     controlled interfaces under per-service identities, that direct query \
                     access is minimal, and that all of it is logged.",
        remediation: Some(
            "Mediate programmatic access to account data through controlled interfaces \
             with per-service identities, minimise direct query access, and log every \
             access.",
        ),
    },
    AwsManagedRequirement {
        name: "protection-of-security-posture-artifacts",
        description: "Workloads should be designed so that the evidence and artifacts \
                      demonstrating their security posture are themselves protected. The \
                      architecture should state where configuration baselines, scan \
                      results, logs, test reports, and attestations are held and who may \
                      change them. The design should ensure that their integrity is \
                      assured and that each is retained for a stated period.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that posture artifacts are held in a controlled location with \
                     restricted write access, integrity assurance and a stated retention.",
        remediation: Some(
            "Store the posture artifacts in a controlled location, restrict who may change \
             them, assure their integrity, and set their retention.",
        ),
    },
    AwsManagedRequirement {
        name: "public-facing-web-application-attack-protection",
        description: "Workloads that expose a public-facing web application should protect \
                      it against the attacks it is exposed to continuously, and not only \
                      at release. The architecture should show either an automated \
                      technical solution that detects and prevents web-based attacks in \
                      front of the application or a documented program of review and \
                      correction. The design should demonstrate how the coverage and \
                      effectiveness of that protection are confirmed.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that each public-facing web application is covered \
                     continuously by an automated attack-prevention solution or a \
                     documented review programme whose effectiveness is confirmed.",
        remediation: Some(
            "Place an automated web attack detection and prevention solution in front of \
             each public-facing application, or run and evidence the equivalent review \
             programme.",
        ),
    },
    AwsManagedRequirement {
        name: "regular-vulnerability-scanning-and-remediation",
        description: "Workloads should be designed to be scanned for vulnerabilities on a \
                      defined schedule, internally and externally, with the findings \
                      resolved. The architecture should state the scan scope and frequency, \
                      the authentication the scans use, and the risk ranking applied to \
                      findings. The design should ensure that each finding is remediated \
                      within the window for its rank and that a rescan confirms \
                      resolution.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that internal and external scans run on schedule with the \
                     stated authentication, that findings are ranked and remediated in \
                     their window, and that a rescan confirms resolution.",
        remediation: Some(
            "Run internal and external vulnerability scans on schedule, rank the findings, \
             remediate within the window for each rank, and rescan to confirm.",
        ),
    },
    AwsManagedRequirement {
        name: "sad-non-retention-after-authorization",
        description: "Workloads that process payment transactions should not retain \
                      sensitive authentication data after authorization has completed, \
                      whether or not it is encrypted. The architecture should identify \
                      every place such data could persist—including logs, traces, caches, \
                      message queues, debugging output, and backups. The design should \
                      show the mechanism that removes it or prevents it being written at \
                      all.",
        domain: "ProtectAccountData",
        evaluation: "Check every place sensitive authentication data could persist, \
                     including logs, traces, caches, queues and backups, and that a \
                     mechanism prevents or removes it after authorization.",
        remediation: Some(
            "Stop sensitive authentication data being written to logs, traces, caches, \
             queues and backups, and delete what authorization has already completed on.",
        ),
    },
    AwsManagedRequirement {
        name: "scheduled-security-activities-and-change-triggered-reviews",
        description: "Workloads should be designed so that recurring security activities \
                      are performed on their defined frequency and a significant change \
                      triggers the reviews that change affects. The architecture should \
                      list each activity with its frequency and owner and the evidence \
                      that it ran. The design should ensure that the changes causing an \
                      activity to be performed ahead of its schedule are defined.",
        domain: "InformationSecurityPolicy",
        evaluation: "Check that each recurring activity has a frequency, an owner and \
                     evidence that it ran, and that defined changes trigger it early.",
        remediation: Some(
            "List the recurring security activities with their frequency and owner, keep \
             the evidence each ran, and trigger them on the changes that affect them.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-change-management-and-environment-separation",
        description: "Workloads should be designed so that changes reach production \
                      through a controlled process and production is separated from the \
                      environments changes are developed and tested in. The architecture \
                      should show the approval, testing, and rollback of each change and \
                      the separation of duties between those who develop and those who \
                      release. The design should ensure that production account data is \
                      not used in test environments.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that changes carry approval, testing and a rollback, that \
                     development and release duties are separated, and that production \
                     account data does not appear in test environments.",
        remediation: Some(
            "Require approval, testing and a rollback plan for each change, separate the \
             develop and release duties, and keep production account data out of test \
             environments.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-configuration-and-system-hardening",
        description: "Workloads should be designed so that system components are \
                      configured and hardened to a defined standard before they carry \
                      traffic or data. The architecture should state the configuration \
                      standard applied, the removal or disabling of unnecessary services, \
                      functions, accounts, and default credentials, and the single primary \
                      function per component where that is required. The design should \
                      ensure that drift from the standard is detected.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that components are deployed from a hardening standard with \
                     defaults changed and unnecessary services removed, and that drift \
                     from the standard is detected.",
        remediation: Some(
            "Deploy each component from the hardening standard, change default \
             credentials, disable what it does not need, and detect drift from the \
             standard.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-data-channel-scoping-and-unintended-data-handling",
        description: "Workloads that exchange data with other parties should scope those \
                      channels so that account data is neither sent nor received where it \
                      was not intended. The architecture should identify the interfaces \
                      that may carry account data and the validation that rejects it on \
                      interfaces that must not. The design should ensure that data which \
                      nonetheless arrives is detected and removed rather than silently \
                      stored.",
        domain: "ProtectAccountData",
        evaluation: "Check which interfaces may carry account data, that the others reject \
                     it, and that data arriving unintentionally is detected and removed.",
        remediation: Some(
            "Declare the interfaces permitted to carry account data, reject it elsewhere, \
             and detect and remove what arrives unintentionally.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-data-lifecycle-and-media-destruction",
        description: "Workloads that store payment account data should secure that data and \
                      the media holding it through to destruction. The architecture should \
                      state how media is inventoried and classified and how it is \
                      protected in storage and in transfer. The design should ensure that \
                      data is rendered unrecoverable once it is no longer needed and that \
                      the destruction of electronic and physical media is performed and \
                      evidenced.",
        domain: "ProtectAccountData",
        evaluation: "Check that media is inventoried and classified, protected in storage \
                     and transfer, and destroyed with evidence when its data is no longer \
                     needed.",
        remediation: Some(
            "Inventory and classify the media holding account data, protect it in storage \
             and transfer, and render its data unrecoverable on destruction with a record \
             of the act.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-development-lifecycle-and-vulnerability-prevention",
        description: "Workloads should be designed so that the software they are built \
                      from is developed to prevent the vulnerability classes they are \
                      exposed to. The architecture should show the secure coding standards \
                      and the training behind them, and the review and testing that detect \
                      injection, broken access control, insecure data handling, and the \
                      other classes in scope. The design should ensure that a change \
                      cannot be released while a known high-risk defect remains.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that secure coding standards and training exist, that review \
                     and testing cover the vulnerability classes in scope, and that a \
                     high-risk defect blocks the release.",
        remediation: Some(
            "Adopt secure coding standards with training, test for the vulnerability \
             classes in scope, and block a release that carries a known high-risk defect.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-payment-software-lifecycle-and-configuration",
        description: "Workloads that use payment software should keep it at a supported, \
                      validated version configured as its vendor's guidance requires. The \
                      architecture should record each payment component and its version, \
                      the vendor guidance it is configured against, and the updates \
                      applied and tested. The design should ensure that a component which \
                      loses validation or support is replaced.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that each payment component is at a supported, validated \
                     version configured to vendor guidance, and that losing validation \
                     triggers its replacement.",
        remediation: Some(
            "Record each payment component's version and configuration against vendor \
             guidance, keep it updated, and replace one that loses validation or support.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-wireless-network-configuration-for-cde",
        description: "Workloads whose cardholder data environment is connected to or \
                      reachable from a wireless network should secure and inventory that \
                      network. The architecture should record the authorized wireless \
                      access points, replace vendor defaults, and require strong \
                      authentication and encryption. The design should ensure that \
                      unauthorized access points are detected and that wireless traffic \
                      reaching the environment is restricted to the flows it needs.",
        domain: "BuildAndMaintainSecureNetworks",
        evaluation: "Check that authorized wireless access points are inventoried with \
                     defaults replaced and strong authentication and encryption, that \
                     rogue access points are detected, and that wireless traffic into the \
                     environment is restricted.",
        remediation: Some(
            "Inventory the authorized access points, replace their defaults, require strong \
             authentication and encryption, scan for rogue access points, and restrict \
             wireless traffic into the environment.",
        ),
    },
    AwsManagedRequirement {
        name: "session-idle-timeout-and-re-authentication",
        description: "Workloads that offer interactive sessions should not leave them \
                      usable indefinitely. The architecture should state the idle period \
                      after which a session is terminated or locked and re-authentication \
                      is required, and should apply it to administrative and remote \
                      sessions. The design should show that session identifiers are \
                      invalidated server-side rather than only hidden from the user.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that an idle timeout forces re-authentication on \
                     administrative and remote sessions and that the session identifier is \
                     invalidated server-side.",
        remediation: Some(
            "Apply an idle timeout to interactive sessions, require re-authentication \
             after it, and invalidate the session server-side.",
        ),
    },
    AwsManagedRequirement {
        name: "stored-account-data-protection-and-retention",
        description: "Workloads that store payment account data should protect it with \
                      cryptography or an equivalent mechanism and hold it only while it is \
                      needed. The architecture should record each store, the protection \
                      applied to it, and the retention period with the business \
                      justification for it. The design should ensure that the deletion \
                      process runs when the period ends, including on the copies held in \
                      backups and archives.",
        domain: "ProtectAccountData",
        evaluation: "Check that each store of account data records its protection, its \
                     retention period and justification, and that deletion covers backups \
                     and archives too.",
        remediation: Some(
            "Protect each store of account data, record its retention period and \
             justification, and delete the expired data from backups and archives as well.",
        ),
    },
    AwsManagedRequirement {
        name: "strong-authentication-and-credential-management",
        description: "Workloads should be designed so that users and services authenticate \
                      with strong credentials managed over their lifecycle. The \
                      architecture should state the authentication factors accepted, the \
                      strength and change requirements for secrets, and how credentials \
                      are transmitted and stored protected. The design should ensure that \
                      initial and reset credentials are issued and forced to change and \
                      that unused credentials are disabled.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that the accepted factors and secret strength are stated, that \
                     credentials are protected in transit and at rest, and that initial, \
                     reset and unused credentials are handled.",
        remediation: Some(
            "Set the authentication factors and secret strength, protect credentials in \
             transit and at rest, force a change on issued credentials, and disable unused \
             ones.",
        ),
    },
    AwsManagedRequirement {
        name: "strong-cryptography-for-cardholder-data-in-transit",
        description: "Workloads that transmit account data over open, public networks \
                      should protect it with strong cryptography and trusted keys and \
                      certificates. The architecture should identify each such \
                      transmission, the protocol version and cipher suites permitted, and \
                      the certificate validation performed. The design should ensure that \
                      a connection which cannot negotiate the required protection is \
                      rejected.",
        domain: "ProtectAccountData",
        evaluation: "Check that every transmission of account data over a public network \
                     negotiates a permitted protocol and cipher with a validated \
                     certificate, and that weaker connections are refused.",
        remediation: Some(
            "Require a permitted protocol version and cipher suite with certificate \
             validation on every public transmission of account data, and refuse the \
             rest.",
        ),
    },
    AwsManagedRequirement {
        name: "strong-cryptography-for-pos-poi-terminal-connections",
        description: "Workloads that connect to point-of-sale and point-of-interaction \
                      terminals should protect those connections with strong cryptography \
                      appropriate to the terminal. The architecture should state how each \
                      terminal authenticates to the workload and the workload to it, and \
                      the cryptography the channel negotiates. The design should ensure \
                      that the keys the terminal holds have a defined injection, rotation, \
                      and retirement path.",
        domain: "ProtectAccountData",
        evaluation: "Check that terminal connections are mutually authenticated with strong \
                     cryptography and that terminal keys have a defined injection, \
                     rotation and retirement path.",
        remediation: Some(
            "Mutually authenticate terminal connections with strong cryptography and define \
             how terminal keys are injected, rotated and retired.",
        ),
    },
    AwsManagedRequirement {
        name: "third-party-service-provider-security-accountability",
        description: "Workloads that depend on service providers should hold each provider \
                      accountable for the security of what it operates. The architecture \
                      should record each provider, the account data and access it is \
                      given, and the requirements it has acknowledged in writing. The \
                      design should ensure that the responsibilities are split explicitly \
                      between the provider and the workload and that the provider's \
                      compliance status is monitored.",
        domain: "InformationSecurityPolicy",
        evaluation: "Check that each service provider is recorded with its access, its \
                     written acknowledgement, the responsibility split and its monitored \
                     compliance status.",
        remediation: Some(
            "Record each service provider's access and written acknowledgement, agree the \
             responsibility split, and monitor its compliance status.",
        ),
    },
    AwsManagedRequirement {
        name: "time-synchronization",
        description: "Workloads should be designed so that the system clocks across their \
                      components are synchronized to a common, trusted time source, \
                      allowing records to be correlated. The architecture should state the \
                      time sources used, the components permitted to change time settings, \
                      and the protection of the time service from tampering. The design \
                      should ensure that a component whose clock has drifted outside \
                      tolerance is detected.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that components synchronize to a common trusted time source, \
                     that only authorized components may change time settings, and that \
                     drift outside tolerance is detected.",
        remediation: Some(
            "Synchronize every component to a common trusted time source, restrict who may \
             change time settings, and alert on clock drift.",
        ),
    },
    AwsManagedRequirement {
        name: "unauthorized-network-access-path-detection",
        description: "Workloads should be designed to detect the network access paths that \
                      were never authorized. The architecture should show how the actual \
                      connectivity of the environment is observed and compared with the \
                      documented permitted flows. The design should ensure that an \
                      unauthorized path, device, or access point is detected and that the \
                      response when one is found is defined.",
        domain: "MonitorAndTestNetworks",
        evaluation: "Check that observed connectivity is compared with the documented \
                     flows, that an unauthorized path or device is detected, and that the \
                     response is defined.",
        remediation: Some(
            "Observe the environment's actual connectivity, compare it with the documented \
             flows, and act on every path or device the documentation does not name.",
        ),
    },
    AwsManagedRequirement {
        name: "unique-user-identification-and-account-lifecycle",
        description: "Workloads should be designed so that every user is identified \
                      uniquely and each account is managed from joining to leaving. The \
                      architecture should forbid shared or generic accounts for individual \
                      activity and state how an account is requested, approved, \
                      provisioned, reviewed, and revoked. The design should ensure that \
                      access is removed promptly when a user's role ends.",
        domain: "ImplementStrongAccessControl",
        evaluation: "Check that each user has a unique account, that shared accounts are \
                     not used for individual activity, and that the account lifecycle ends \
                     with prompt revocation.",
        remediation: Some(
            "Give every user a unique account, remove shared accounts from individual use, \
             and revoke access promptly when a role ends.",
        ),
    },
    AwsManagedRequirement {
        name: "vulnerability-identification-and-patch-management",
        description: "Workloads should be designed so that vulnerabilities in their \
                      components are identified from authoritative sources and patched \
                      within a window set by their risk. The architecture should state the \
                      sources monitored, how a vulnerability is matched to the deployed \
                      components, the risk ranking applied, and the patch window for each \
                      rank. The design should ensure that a component which cannot be \
                      patched is otherwise protected.",
        domain: "MaintainVulnerabilityManagement",
        evaluation: "Check that authoritative vulnerability sources are monitored and \
                     matched to deployed components, that findings are ranked, and that \
                     each is patched in its window or compensated for.",
        remediation: Some(
            "Monitor authoritative vulnerability sources, match them to the deployed \
             inventory, and patch within the window for each rank or compensate where a \
             patch is impossible.",
        ),
    },
];
