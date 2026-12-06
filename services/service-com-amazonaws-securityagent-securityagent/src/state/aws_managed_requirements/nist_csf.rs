// SPDX-License-Identifier: CC0-1.0

//! The requirement content the NIST CSF pack ships with: the workload requirements the
//! pack derives from the NIST Cybersecurity Framework, one table entry per requirement the
//! pack defines, with the framework FUNCTION each belongs to (Govern, Identify, Protect,
//! Detect, Respond, Recover) as the entry's `domain`.
//!
//! Each `description` is the requirement's published statement — what the workload must
//! support and what its design has to demonstrate — because that is the text a client
//! renders or evaluates the requirement from; a summary line would read as a different,
//! weaker rule.
//!
//! WHICH TEXT IS WHICH: the pack's requirement NAMES and the count of them are recorded —
//! they are what a fresh account's `ListSecurityRequirements` reports for this pack. Where
//! the corpus states a statement's wording, it is written here VERBATIM, as the whole
//! string (the adverse-event, AI-component, compliance-driven and comprehensive-logging
//! requirements below), and where it quotes a statement's opening only, that opening is
//! verbatim and the clauses after it continue in this pack's voice (no statement of this
//! pack is quoted that way any longer). The statements the corpus has not quoted are
//! written in this pack's published voice — a workload-design statement opening "Workloads
//! should be designed to ...", "Workloads that ... should ..." or "Workload architectures
//! should ...", the enumerated specifics it includes, and a closing clause stating what the
//! design should ensure — because that is the form every quoted statement of this pack is
//! published in. The `domain`, `evaluation` and `remediation` beside each statement are
//! written to the structure of the framework function the requirement belongs to, not
//! recorded. A later recording of the exact wording replaces what is here rather than being
//! judged equal to it.

use super::AwsManagedRequirement;

/// The requirements the NIST CSF pack ships with, complete: the thirty-seven requirements
/// the pack defines, in name order.
pub const NIST_CSF_PACK_REQUIREMENTS: [AwsManagedRequirement; 37] = [
    AwsManagedRequirement {
        name: "adverse-event-analysis-and-threat-intelligence-integration",
        description: "Workloads should be designed to support the detection and analysis \
                      of anomalies, indicators of compromise (IoCs), and other \
                      potentially adverse events. This includes emitting sufficient \
                      telemetry from all workload components to enable multi-source \
                      correlation, integrating cyber threat intelligence (CTI) to \
                      contextualize observed anomalies against known tactics, techniques, \
                      and procedures (TTPs), and establishing defined criteria for \
                      escalating adverse events to formal incident declarations. The \
                      design should ensure that adverse event information flows to \
                      authorized personnel and automated response tooling in a timely \
                      manner, enabling accurate impact and scope estimation.",
        domain: "Detect",
        evaluation: "Check that adverse events are correlated across sources and against \
                     a threat intelligence source, that each correlation is recorded, and \
                     that the escalation criteria for declaring an incident are defined.",
        remediation: Some(
            "Subscribe the detection pipeline to a threat intelligence feed, record the \
             characterization of each adverse event and publish the criteria that \
             escalate one to an incident.",
        ),
    },
    AwsManagedRequirement {
        name: "ai-component-risk-assessment-and-security-integration",
        description: "Workloads that incorporate AI or machine learning components \
                      — such as inference endpoints, LLM integrations, ML training \
                      pipelines, or AI-assisted decision systems — should proactively \
                      identify and address the unique security and privacy risks those \
                      components introduce. AI systems can expand a workload's attack \
                      surface through adversarial input manipulation, data poisoning of \
                      training or fine-tuning datasets, model inversion attacks, and \
                      large-scale privacy exposure from data processing. Security risk \
                      assessment for AI components is recommended to be integrated with \
                      the workload's broader threat model and risk management approach, \
                      covering the full AI lifecycle from design through deployment and \
                      ongoing evaluation.",
        domain: "Identify",
        evaluation: "Check that the security and privacy risks each AI component \
                     introduces — adversarial input, data poisoning, model inversion and \
                     privacy exposure — are assessed across the full AI lifecycle and \
                     carried in the workload's own threat model and risk management.",
        remediation: Some(
            "Assess the security and privacy risk of each AI component over its whole \
             lifecycle, from design through deployment and ongoing evaluation, and \
             integrate the result into the workload's threat model and risk management \
             approach.",
        ),
    },
    AwsManagedRequirement {
        name: "compliance-driven-workload-security-design",
        description: "Workload architectures should reflect a clear understanding of the \
                      legal, regulatory, and contractual cybersecurity obligations \
                      applicable to the data they process and the services they provide. \
                      Applicable compliance regimes (such as HIPAA, PCI DSS, GDPR, FISMA, \
                      or sector-specific regulations) impose minimum security standards — \
                      including data protection, access control, audit logging, and breach \
                      notification — that should be translated into concrete architectural \
                      decisions. Contractual obligations from customers or supply chain \
                      partners may impose additional requirements beyond legal minimums and \
                      should similarly be incorporated into the workload's security design. \
                      Stakeholder and service dependencies should be understood so that \
                      compliance scope, impact boundaries, and recovery priorities are \
                      accurately reflected in the architecture.",
        domain: "Govern",
        evaluation: "Check that the compliance regimes applicable to the workload's data \
                     and services are identified, that the minimum standards each imposes \
                     are translated into architectural decisions, that contractual \
                     obligations beyond those minimums are incorporated as well, and that \
                     stakeholder and service dependencies inform compliance scope, impact \
                     boundaries and recovery priorities.",
        remediation: Some(
            "Identify the legal, regulatory and contractual obligations the workload is \
             subject to, translate the standards they impose into concrete architectural \
             decisions, and reflect the stakeholder and service dependencies in the \
             compliance scope, impact boundaries and recovery priorities of the design.",
        ),
    },
    AwsManagedRequirement {
        name: "comprehensive-logging-and-continuous-monitoring-coverage",
        description: "Workloads should generate structured log records across all \
                      relevant components — including application logic, network traffic, \
                      runtime environments, and integrations with external service \
                      providers — and make those logs continuously available to monitoring \
                      and detection systems. Without deliberate design of logging coverage \
                      and monitoring pipelines, the workload creates blind spots that delay \
                      or prevent detection of attacks, compromises, and anomalous \
                      behavior. The architecture should establish persistent visibility \
                      into the workload's environment, enabling timely discovery of \
                      indicators of compromise and adverse events that support effective \
                      incident response.",
        domain: "Detect",
        evaluation: "Check that every relevant component — application logic, network \
                     traffic, runtime environments and external service provider \
                     integrations — emits structured log records, and that those records \
                     are continuously available to the monitoring and detection systems \
                     that discover indicators of compromise and adverse events.",
        remediation: Some(
            "Design the logging coverage and the monitoring pipeline together: emit \
             structured records from every relevant component and stream them to the \
             detection systems, so the workload keeps persistent visibility instead of \
             blind spots.",
        ),
    },
    AwsManagedRequirement {
        name: "continuous-workload-cybersecurity-risk-management",
        description: "Workloads should be designed so that cybersecurity risk is managed \
                      continuously rather than assessed once at design time. This includes \
                      feeding changes to the workload, its dependencies, its data, and the \
                      threat landscape back into the risk assessment, and tracking each \
                      resulting risk to a recorded decision. The design should ensure that \
                      the current risk position is reported to the owner accountable for \
                      accepting it.",
        domain: "Identify",
        evaluation: "Check that changes to the workload, its dependencies and the threat \
                     landscape re-enter the risk assessment, and that each resulting risk \
                     is tracked to a recorded decision.",
        remediation: Some(
            "Feed workload, dependency and threat changes back into the risk assessment \
             on a defined cadence and track every resulting risk to an accountable \
             decision.",
        ),
    },
    AwsManagedRequirement {
        name: "forensic-readiness-and-evidence-integrity-for-workloads",
        description: "Workloads should be designed to preserve the evidence an \
                      investigation needs without destroying it in the course of \
                      responding. This includes identifying the artifacts an investigator \
                      would require, keeping them where responders can reach them under \
                      incident conditions, and protecting them from modification or \
                      deletion by the identities the incident may have compromised. The \
                      design should ensure that the chain of custody is recorded from \
                      collection onwards.",
        domain: "Respond",
        evaluation: "Check that the artifacts an investigation needs are identified and \
                     retained outside the control of the identities under investigation, \
                     and that their chain of custody is recorded.",
        remediation: Some(
            "Identify the forensic artifacts the workload must preserve, copy them to a \
             destination the compromised identities cannot alter, and record their chain \
             of custody.",
        ),
    },
    AwsManagedRequirement {
        name: "holistic-cybersecurity-coverage-across-all-risk-functions",
        description: "Workloads should be designed to address the whole cybersecurity \
                      risk lifecycle — governing, identifying, protecting, detecting, \
                      responding to, and recovering from risk — rather than a subset of \
                      it. This includes demonstrating coverage of each function and naming \
                      the mechanisms that serve it. The design should ensure that no \
                      function is left to an assumption about another team or another \
                      system.",
        domain: "Govern",
        evaluation: "Check that the design names the mechanisms covering each risk \
                     function and that no function is covered only by an assumption about \
                     another team or system.",
        remediation: Some(
            "Map the workload's mechanisms onto every risk function and close the \
             functions covered only by assumption with a named owner and control.",
        ),
    },
    AwsManagedRequirement {
        name: "incident-response-recovery-communication-planning",
        description: "Workloads should be designed so that recovery from an incident is \
                      planned and communicated rather than improvised. This includes \
                      stating who is informed of recovery progress, through which channel, \
                      and at which points — internal stakeholders, customers, and any \
                      regulator or partner with a notification right. The design should \
                      ensure that the information those recipients need is obtainable from \
                      the workload while the recovery is in progress.",
        domain: "Recover",
        evaluation: "Check that the recovery communication plan names its recipients, \
                     channels and trigger points, and that the workload can produce the \
                     information each recipient is owed during a recovery.",
        remediation: Some(
            "Write the recovery communication plan with its recipients, channels and \
             trigger points, and make the status it reports observable from the workload.",
        ),
    },
    AwsManagedRequirement {
        name: "least-privilege-and-separation-of-duties-for-workload-access",
        description: "Workloads should be designed so that access is granted at the \
                      minimum scope each task requires and duties whose combination would \
                      let a single identity act unchecked are separated. This includes \
                      enumerating the roles that reach the workload, the permissions each \
                      holds, and the pairs of duties kept apart. The design should ensure \
                      that a grant is reviewed and withdrawn once the task no longer needs \
                      it.",
        domain: "Protect",
        evaluation: "Check that each role's permissions match the task it performs, that \
                     conflicting duties are held by different identities, and that grants \
                     are reviewed and withdrawn when the task ends.",
        remediation: Some(
            "Scope each role to the task it performs, split the duties whose combination \
             would go unchecked, and withdraw grants the task no longer needs.",
        ),
    },
    AwsManagedRequirement {
        name: "platform-configuration-software-lifecycle-management",
        description: "Workloads should be designed so that the platforms and software \
                      they run on are configured from a managed baseline and kept inside \
                      their supported lifecycle. This includes stating where the baseline \
                      comes from, how drift from it is detected and corrected, and how \
                      versions approaching end of support are identified ahead of time. \
                      The design should ensure that an update is tested and rolled out \
                      without leaving a component unpatched.",
        domain: "Protect",
        evaluation: "Check that components are deployed from a managed baseline, that \
                     drift and end-of-support versions are detected, and that updates \
                     reach every component.",
        remediation: Some(
            "Deploy from a managed baseline, detect and correct drift, and schedule \
             updates so no component is left on an unsupported or unpatched version.",
        ),
    },
    AwsManagedRequirement {
        name: "privacy-cybersecurity-coordinated-risk-management",
        description: "Workloads that process personal data should manage privacy risk and \
                      cybersecurity risk in coordination rather than in separate \
                      programs. This includes identifying the personal data handled and \
                      the purposes it is processed for, and naming the controls that serve \
                      both the security and the privacy obligation. The design should \
                      ensure that a decision taken for one is assessed against the other.",
        domain: "Govern",
        evaluation: "Check that the personal data handled and its purposes are recorded, \
                     and that security decisions affecting it are assessed for their \
                     privacy consequence.",
        remediation: Some(
            "Record the personal data the workload processes and its purposes, and assess \
             each security decision touching it against the privacy obligation.",
        ),
    },
    AwsManagedRequirement {
        name: "risk-informed-security-control-selection-and-prioritization",
        description: "Workloads should be designed so that the controls they implement are \
                      selected and sequenced from assessed risk rather than applied \
                      uniformly. This includes linking each control to the risk it reduces \
                      and justifying the controls left out. The design should ensure that \
                      the risk that remains is accepted by an accountable owner.",
        domain: "Govern",
        evaluation: "Check that each implemented control names the risk it reduces, that \
                     omissions are justified, and that residual risk carries a recorded \
                     acceptance.",
        remediation: Some(
            "Link every control to the assessed risk it reduces, justify what is left \
             out, and record the acceptance of the risk that remains.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-software-development-lifecycle-integration",
        description: "Workloads should be designed so that security activities are \
                      integrated into every phase of the software development lifecycle \
                      rather than appended to a release. This includes showing where \
                      threat modeling, secure coding standards, peer review, dependency \
                      analysis, and security testing occur. The design should ensure that \
                      a change cannot reach production without the activities its risk \
                      level requires.",
        domain: "Protect",
        evaluation: "Check that threat modelling, review, dependency analysis and security \
                     testing are placed in the lifecycle and that a release is blocked \
                     when the activities its risk requires have not run.",
        remediation: Some(
            "Place the security activities each phase needs into the delivery process and \
             block a release whose required activities have not run.",
        ),
    },
    AwsManagedRequirement {
        name: "security-control-mapping-to-recognized-frameworks",
        description: "Workloads should be designed so that their controls map to the \
                      recognized cybersecurity framework or frameworks the organization \
                      has adopted, so that coverage and gaps can be stated in a common \
                      language. This includes recording the mapping and keeping it current \
                      as controls change. The design should ensure that every framework \
                      outcome no implemented control satisfies is identified.",
        domain: "Govern",
        evaluation: "Check that a current mapping from implemented controls to framework \
                     outcomes exists and that unsatisfied outcomes are listed.",
        remediation: Some(
            "Map each implemented control to the framework outcomes it serves, keep the \
             mapping current and list the outcomes still unsatisfied.",
        ),
    },
    AwsManagedRequirement {
        name: "security-design-consistency-and-repeatable-pattern-application",
        description: "Workloads should be designed to apply security through consistent, \
                      repeatable patterns rather than per-component decisions. This \
                      includes identifying the approved patterns the workload builds on \
                      and showing that components with the same security requirement use \
                      the same pattern. The design should ensure that every deviation is \
                      justified, so that a reviewer can tell an exception from an \
                      oversight.",
        domain: "Protect",
        evaluation: "Check that components with the same security requirement use the same \
                     approved pattern and that each deviation carries a recorded \
                     justification.",
        remediation: Some(
            "Adopt the approved pattern for each security requirement, apply it uniformly \
             and record a justification for every deviation.",
        ),
    },
    AwsManagedRequirement {
        name: "sensitive-data-inventory-classification-and-flow-documentation",
        description: "Workloads should be designed to know what sensitive data they hold, \
                      how that data is classified, and where it flows. This includes \
                      inventorying each store and interface that handles sensitive data \
                      and recording the classification applied to it. The design should \
                      ensure that the flows between components and to third parties are \
                      documented together with the controls each flow relies on.",
        domain: "Identify",
        evaluation: "Check that every store and interface handling sensitive data is \
                     inventoried with its classification and that each flow is documented \
                     with the controls protecting it.",
        remediation: Some(
            "Inventory and classify the stores and interfaces holding sensitive data and \
             document every flow between them with the controls it depends on.",
        ),
    },
    AwsManagedRequirement {
        name: "software-supply-chain-integrity-and-acquisition-verification",
        description: "Workloads should be designed so that acquired software is verified \
                      before it is trusted and its provenance remains known after \
                      deployment. This includes stating how components are obtained, how \
                      their integrity and origin are verified, and how an inventory of \
                      what is deployed is maintained. The design should ensure that a \
                      compromised or withdrawn component is identified and replaced.",
        domain: "Identify",
        evaluation: "Check that acquired components are integrity- and \
                     provenance-verified before use, that a deployed inventory is \
                     maintained, and that a withdrawn component can be located.",
        remediation: Some(
            "Verify the integrity and origin of every acquired component, keep an \
             inventory of what is deployed, and use it to find and replace a component \
             that becomes untrusted.",
        ),
    },
    AwsManagedRequirement {
        name: "structured-incident-triage-escalation-and-recovery",
        description: "Workloads should be designed so that the incidents affecting them \
                      are triaged, escalated, and recovered through a defined process \
                      rather than ad hoc. This includes defining the severity levels, the \
                      evidence collected at triage, the escalation path and timing for \
                      each severity, and the handover from containment to recovery. The \
                      design should ensure that the response to an incident does not \
                      depend on who answers it.",
        domain: "Respond",
        evaluation: "Check that severity levels, triage evidence, escalation paths and the \
                     containment-to-recovery handover are defined and exercised.",
        remediation: Some(
            "Define the severity levels, the triage evidence, the escalation path per \
             severity and the handover into recovery, and exercise the process.",
        ),
    },
    AwsManagedRequirement {
        name: "structured-post-incident-recovery-and-return-to-operations",
        description: "Workloads should be designed so that returning to normal operation \
                      after an incident follows a structured, verified sequence. This \
                      includes stating the order in which services are restored, the \
                      checks that confirm a restored component is free of the original \
                      cause, and the validation that proves data integrity. The design \
                      should ensure that the criteria for declaring operations normal \
                      again are defined in advance.",
        domain: "Recover",
        evaluation: "Check that the restoration order, the checks for the original cause, \
                     the data integrity validation and the return-to-normal criteria are \
                     all defined.",
        remediation: Some(
            "Write the restoration sequence with the checks that confirm the cause is \
             gone, the data integrity validation and the criteria for declaring \
             operations normal.",
        ),
    },
    AwsManagedRequirement {
        name: "third-party-dependency-risk-assessment-and-governance",
        description: "Workloads that depend on third parties and their services should \
                      assess those parties for cybersecurity risk and govern them for the \
                      life of the relationship. This includes identifying each dependency, \
                      the data and access it is granted, and the security requirements it \
                      is held to. The design should ensure that monitoring and review \
                      confirm each dependency continues to meet them.",
        domain: "Govern",
        evaluation: "Check that each third party is assessed before use, holds only the \
                     data and access it needs, and is reviewed against its security \
                     requirements for as long as the relationship lasts.",
        remediation: Some(
            "Assess every third party before granting access, record the security \
             requirements it is held to, and review its compliance for the life of the \
             relationship.",
        ),
    },
    AwsManagedRequirement {
        name: "user-third-party-activity-monitoring-for-anomaly-detection",
        description: "Workloads should be designed to monitor the activity of users and \
                      third parties for behavior that deviates from what is expected. \
                      This includes recording the authentication, authorization, and \
                      data-access activity of each identity and establishing what normal \
                      looks like for it. The design should ensure that a deviation which \
                      could indicate misuse or a compromised credential is raised for \
                      review.",
        domain: "Detect",
        evaluation: "Check that user and third-party activity is recorded per identity, \
                     compared against an expected baseline, and escalated for review when \
                     it deviates.",
        remediation: Some(
            "Record each identity's activity, baseline what is normal for it and raise \
             deviations for review rather than only storing the records.",
        ),
    },
    AwsManagedRequirement {
        name: "vulnerability-disclosure-and-change-risk-management",
        description: "Workloads should be designed so that vulnerabilities in them have a \
                      route to disclosure and the changes made to remediate them are \
                      themselves risk-assessed. This includes publishing how a \
                      vulnerability is reported and acknowledged and how a report is \
                      triaged to an owner and a remediation window. The design should \
                      ensure that an emergency change is assessed, approved, and recorded \
                      without bypassing the controls it affects.",
        domain: "Identify",
        evaluation: "Check that a disclosure route is published and triaged to owners with \
                     remediation windows, and that emergency changes are assessed, \
                     approved and recorded.",
        remediation: Some(
            "Publish a vulnerability disclosure route, triage each report to an owner and \
             a window, and risk-assess and record the changes that remediate them.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-asset-inventory-and-lifecycle-management",
        description: "Workloads should be designed so that every asset they are composed \
                      of is inventoried and managed from provisioning through to \
                      decommissioning. This includes showing how assets are discovered and \
                      how each is recorded with an owner and a classification. The design \
                      should ensure that decommissioning removes an asset's access, its \
                      data, and its credentials rather than only its compute.",
        domain: "Identify",
        evaluation: "Check that assets are discovered rather than registered by hand, that \
                     each carries an owner and a classification, and that \
                     decommissioning removes its access, data and credentials.",
        remediation: Some(
            "Discover the workload's assets continuously, record an owner and \
             classification for each, and make decommissioning remove its access, data \
             and credentials.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-backup-integrity-and-recovery-verification",
        description: "Workloads should be designed so that the backups they rely on are \
                      protected from the events those backups exist to survive and their \
                      recoverability is proven. This includes stating what is backed up \
                      and how often, where the copies are held and under whose control, \
                      and how they are protected from deletion or encryption by an \
                      attacker. The design should ensure that a restore is exercised and \
                      its result verified.",
        domain: "Protect",
        evaluation: "Check that backups are held outside the control of the identities \
                     that could destroy the originals and that a restore has been \
                     exercised and verified.",
        remediation: Some(
            "Hold backup copies under separate control with deletion protection, and \
             exercise and verify a restore on a defined schedule.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-continuous-monitoring-and-adverse-event-detection",
        description: "Workloads should be designed to be monitored continuously, so that \
                      adverse events are detected while they can still be acted on. This \
                      includes identifying the events watched for, the sources each \
                      detection draws on, and the latency between an event and its \
                      detection. The design should ensure that each detection is delivered \
                      to a destination that acts on it.",
        domain: "Detect",
        evaluation: "Check that the events watched for are enumerated with their sources, \
                     that detection latency is stated, and that each detection reaches a \
                     destination that acts on it.",
        remediation: Some(
            "Enumerate the adverse events the workload must detect, wire each to a \
             monitoring source, and deliver the detections to an owner that acts on them.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-cybersecurity-risk-assessment",
        description: "Workloads should be designed from an explicit assessment of the \
                      cybersecurity risk they carry, against the assets they hold and the \
                      threats they face. This includes stating the assets in scope, the \
                      threats considered, and the likelihood and impact assigned to each. \
                      The design should ensure that the resulting risk position is the \
                      basis the workload's control selection is derived from.",
        domain: "Identify",
        evaluation: "Check that the assessment names the assets and threats in scope with \
                     a likelihood and impact for each, and that the control selection \
                     follows from it.",
        remediation: Some(
            "Assess the workload's risk against its assets and threats, rate each for \
             likelihood and impact, and derive the control selection from the result.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-cybersecurity-risk-prioritization-action-planning",
        description: "Workloads should be designed so that assessed risks are prioritized \
                      and turned into a plan with owners and dates. This includes ranking \
                      the recorded risks and stating the response chosen for each — \
                      mitigate, transfer, avoid, or accept — together with the action, the \
                      owner, and the target date that follow from that choice. The design \
                      should ensure that progress against the plan is tracked.",
        domain: "Identify",
        evaluation: "Check that recorded risks are ranked, that each carries a chosen \
                     response with an action, an owner and a date, and that progress is \
                     tracked.",
        remediation: Some(
            "Rank the assessed risks, choose and record a response for each with an \
             action, an owner and a target date, and track the plan to completion.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-data-lifecycle-cia-protection",
        description: "Workloads should be designed to protect the confidentiality, \
                      integrity, and availability of data at every stage of its lifecycle. \
                      This includes showing the controls applied to data in transit, in \
                      use, at rest, and at destruction. The design should ensure that \
                      integrity and availability are addressed alongside confidentiality \
                      rather than assumed from encryption.",
        domain: "Protect",
        evaluation: "Check that each lifecycle stage names the controls protecting \
                     confidentiality, integrity and availability, and that integrity and \
                     availability are not left to the encryption control.",
        remediation: Some(
            "State the controls protecting data in transit, in use, at rest and at \
             destruction, and add the integrity and availability controls encryption does \
             not provide.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-identity-authentication-and-access-control",
        description: "Workloads should be designed so that every identity that reaches \
                      them — human, service, or federated — is authenticated and \
                      authorized in proportion to what it can reach. This includes \
                      enumerating the identity sources the workload trusts, the strength \
                      of authentication required of each, and how authorizations are \
                      expressed and evaluated at the point of access. The design should \
                      ensure that access is revoked promptly when an identity changes or \
                      leaves.",
        domain: "Protect",
        evaluation: "Check that every identity class authenticates against a trusted \
                     source at a proportionate strength, that authorization is evaluated \
                     at the point of access, and that revocation is prompt.",
        remediation: Some(
            "Authenticate each identity class against a trusted source at a proportionate \
             strength, evaluate authorization at the access point, and revoke access as \
             identities change.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-incident-containment-and-eradication-design",
        description: "Workloads should be designed so that an incident can be contained \
                      and its cause eradicated without a full outage. This includes \
                      showing how a compromised component, credential, or network path is \
                      isolated, how that isolation is invoked, and what function it costs \
                      while it is in place. The design should ensure that the cause is \
                      removed before the component is returned to service.",
        domain: "Respond",
        evaluation: "Check that isolation of a component, credential or path is possible \
                     and invokable, that its cost in function is known, and that return \
                     to service requires the cause to be removed.",
        remediation: Some(
            "Build invokable isolation for components, credentials and network paths, \
             document what each costs, and gate return to service on eradicating the \
             cause.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-incident-recovery-architecture-and-communication",
        description: "Workloads should be designed so that recovery is a property of the \
                      architecture rather than only of the runbook. This includes stating \
                      the recovery point and recovery time the workload is built to meet \
                      and the components and data each restoration step depends on. The \
                      design should ensure that recovery status is observed and \
                      communicated while the restoration is in progress.",
        domain: "Recover",
        evaluation: "Check that the recovery point and time objectives are stated and \
                     supported by the architecture, and that recovery status is observable \
                     while a restoration runs.",
        remediation: Some(
            "State the recovery point and time the workload must meet, build the \
             architecture that delivers them, and make recovery progress observable.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-incident-response-readiness",
        description: "Workloads should be designed to be ready to be responded to before \
                      an incident occurs. This includes showing that responders have the \
                      access, the telemetry, and the runbooks they need, and that those \
                      are exercised rather than only documented. The design should ensure \
                      that the response plan names the roles accountable for each step.",
        domain: "Respond",
        evaluation: "Check that responder access, telemetry and runbooks exist, are \
                     exercised, and that the plan names an accountable role for each \
                     step.",
        remediation: Some(
            "Pre-provision responder access and telemetry, write the runbooks, name the \
             accountable roles, and exercise the plan against a simulated event.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-infrastructure-resilience-architecture",
        description: "Workloads should be designed so that the infrastructure they run on \
                      resists and withstands adverse events. This includes showing the \
                      redundancy of each layer, the failure domains it spans, and the \
                      behavior of the workload when a domain is lost. The design should \
                      ensure that the capacity and configuration of the surviving domains \
                      are sufficient.",
        domain: "Protect",
        evaluation: "Check that each layer's redundancy and failure domains are stated, \
                     that the behaviour on losing a domain is known, and that the \
                     survivors carry the load.",
        remediation: Some(
            "Spread each layer across failure domains, size the survivors for the whole \
             load, and verify the workload's behaviour when a domain is lost.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-network-protection-and-continuous-monitoring",
        description: "Workloads should be designed so that their networks are protected at \
                      the boundaries and between the internal zones, and so that the \
                      traffic is monitored continuously. This includes documenting the \
                      zones and the paths permitted between them and the controls \
                      enforcing each path. The design should ensure that telemetry shows \
                      what traffic actually flowed, so that an unexpected path is detected \
                      rather than assumed impossible.",
        domain: "Protect",
        evaluation: "Check that zones and permitted paths are documented and enforced, and \
                     that flow telemetry is compared against them so an unexpected path \
                     is detected.",
        remediation: Some(
            "Document the network zones and permitted paths, enforce them between zones as \
             well as at the edge, and compare flow telemetry against the documented \
             paths.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-resilience-and-availability-architecture",
        description: "Workloads should be designed to meet a stated availability objective \
                      under both failure and attack. This includes stating the objective \
                      and showing the architecture that delivers it. The design should \
                      demonstrate how load shedding, throttling, and isolation keep the \
                      workload available when demand or an attack exceeds what it was \
                      provisioned for.",
        domain: "Protect",
        evaluation: "Check that an availability objective is stated, that the architecture \
                     meets it, and that shedding, throttling and isolation keep the \
                     workload serving under excess demand.",
        remediation: Some(
            "State the availability objective, build to it, and add shedding, throttling \
             and isolation so excess demand degrades the workload instead of failing it.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-risk-visibility-and-communication-design",
        description: "Workloads should be designed so that their security risk position is \
                      visible to the people accountable for it. This includes stating what \
                      risk information is produced, how it is aggregated, who receives it, \
                      and how often. The design should ensure that the information is \
                      sufficient for an accountable owner to make a decision without \
                      asking the implementation team.",
        domain: "Govern",
        evaluation: "Check that risk information is produced, aggregated and delivered to \
                     named recipients on a stated cadence, and that it is sufficient to \
                     decide on without further enquiry.",
        remediation: Some(
            "Publish the workload's risk position to its accountable owners on a stated \
             cadence, in the form a decision can be taken from.",
        ),
    },
    AwsManagedRequirement {
        name: "workload-third-party-dependency-risk-management",
        description: "Workloads should be designed so that the risk arising from the \
                      third-party components and services they run on is managed \
                      throughout the workload's life. This includes recording each \
                      dependency with its criticality, the failure and compromise modes it \
                      introduces, and the mitigations in place for each. The design should \
                      ensure that a dependency which becomes unsupported or untrusted has \
                      a replacement plan.",
        domain: "Govern",
        evaluation: "Check that each third-party dependency is recorded with its \
                     criticality, failure and compromise modes, mitigations and a \
                     replacement plan.",
        remediation: Some(
            "Record every third-party dependency with its criticality and failure modes, \
             mitigate each, and keep a replacement plan for the ones that matter.",
        ),
    },
];
