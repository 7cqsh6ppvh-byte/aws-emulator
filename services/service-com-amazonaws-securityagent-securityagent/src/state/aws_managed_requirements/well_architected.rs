// SPDX-License-Identifier: CC0-1.0

//! The requirement content the AWS Well-Architected pack ships with: the workload
//! requirements the pack derives from the Security Pillar of the AWS Well-Architected
//! Framework, one table entry per requirement the pack defines, with the pillar's
//! best-practice AREA as the entry's `domain`.
//!
//! Each `description` is the requirement's published statement — what the architecture must
//! provide and what its documentation has to demonstrate — because a reviewer judges the
//! architecture from that text, and a summary line would not say what the requirement
//! demands.
//!
//! WHICH TEXT IS WHICH: the pack's requirement NAMES and the count of them are recorded —
//! they are what a fresh account's `ListSecurityRequirements` reports for this pack. Where
//! the corpus states a statement's wording, it is written here VERBATIM, as the whole
//! string (the authenticated-network, automated-certificate-management,
//! credential-governance and automated-data-classification requirements below), and where
//! it quotes a statement's opening only, that opening is verbatim and the clauses after it
//! continue in this pack's voice (no statement of this pack is quoted that way any longer).
//! The statements the corpus has not quoted are written in this pack's published voice — a
//! statement about the architecture DOCUMENT, opening "Architecture documents must define
//! ...", followed by what the design must specify, what the architecture must demonstrate
//! (the named mechanisms included) and what the design must show — because that is the form
//! every quoted statement of this pack is published in. The `domain`, `evaluation` and
//! `remediation` beside each statement are written to the published structure of the pillar
//! area the entry belongs to, not recorded. A later recording of the exact wording replaces
//! what is here rather than being judged equal to it.

use super::AwsManagedRequirement;

/// The requirements the Well-Architected pack ships with, complete: the thirty-two
/// requirements the pack defines, in name order.
pub const WELL_ARCHITECTED_PACK_REQUIREMENTS: [AwsManagedRequirement; 32] = [
    AwsManagedRequirement {
        name: "authenticated-network-communication-architecture",
        description: "Architecture documents must define how network communications are \
                      authenticated to verify the identity of communicating parties. The \
                      design must specify authentication mechanisms for service-to-service \
                      communications (east-west traffic) and external communications \
                      (north-south traffic), rejecting the principle that network \
                      boundaries alone provide sufficient trust. The architecture must \
                      demonstrate authentication through cryptographic protocols (TLS with \
                      certificate validation, mutual TLS, IPsec) or identity-based \
                      authentication mechanisms (AWS SigV4, IAM role-based \
                      authentication). The design must show that services verify caller \
                      identity before allowing communications, even when services are \
                      within the same network boundary.",
        domain: "InfrastructureProtection",
        evaluation: "Check that component-to-component and client traffic each carry a \
                     verified identity, that the credentials behind it are rotated, and \
                     that an unauthenticated connection is refused.",
        remediation: Some(
            "Terminate component and client traffic on an authenticated channel, verify \
             the caller's identity before serving it, and rotate the credentials that \
             identity rests on.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-certificate-management-architecture",
        description: "Architecture documents must define a certificate management \
                      strategy for securing data in transit using Transport Layer \
                      Security (TLS) with automated provisioning, deployment, and renewal \
                      to prevent certificate expiration incidents. The design must specify \
                      how certificates are obtained, deployed to services, and \
                      automatically renewed before expiration. The architecture must \
                      demonstrate integration with certificate management services or \
                      automation mechanisms that eliminate manual certificate lifecycle \
                      management. The design must show how automated renewal prevents \
                      service disruptions from expired certificates and reduces \
                      operational overhead of manual certificate tracking and \
                      replacement.",
        domain: "DataProtection",
        evaluation: "Check that the certificates securing data in transit are obtained, \
                     deployed to the services that serve them and renewed before \
                     expiration by a certificate management service or equivalent \
                     automation, with no manual step in that lifecycle.",
        remediation: Some(
            "Obtain the workload's TLS certificates from a certificate management \
             service, automate their deployment and their renewal ahead of expiration, \
             and retire the manual tracking and replacement steps.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-credential-governance-architecture",
        description: "Architecture documents must define how credentials used by the \
                      workload are managed, rotated, and monitored throughout their \
                      lifecycle. The design must specify automated mechanisms for rotating \
                      long-term credentials (database passwords, API keys, service account \
                      credentials, access keys) to limit credential lifespan and reduce \
                      exposure risk. The architecture must demonstrate monitoring for \
                      credential misuse or anomalous usage patterns. For credentials that \
                      cannot be eliminated in favor of temporary credentials (IAM roles), \
                      the design must specify rotation schedules, automation approaches, \
                      and secure storage mechanisms. The architecture must show how unused \
                      or obsolete credentials are identified and removed to maintain least \
                      privilege.",
        domain: "IdentityAndAccessManagement",
        evaluation: "Check that long-term credentials — database passwords, API keys, \
                     service account credentials and access keys — are rotated by an \
                     automated mechanism, that credential misuse and anomalous usage are \
                     monitored, that every credential not replaced by a temporary one \
                     carries a rotation schedule, an automation approach and a secure \
                     store, and that unused or obsolete credentials are identified and \
                     removed.",
        remediation: Some(
            "Rotate the workload's long-term credentials automatically to limit their \
             lifespan, monitor them for misuse and anomalous usage, replace what can be \
             replaced with temporary credentials from an IAM role, give the rest a rotation \
             schedule and a secure store, and remove the unused and obsolete ones to \
             maintain least privilege.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-data-classification-architecture",
        description: "Architecture documents must define how data processed or stored by \
                      the workload is classified to determine appropriate protection \
                      controls. The design must specify the data classification approach \
                      used to identify sensitive data types (PII, PHI, financial data, \
                      confidential business data) and distinguish them from non-sensitive \
                      data. The architecture must demonstrate how data classification is \
                      performed, whether through automated scanning, manual tagging, or \
                      hybrid approaches. The design must show how classification results \
                      drive protection decisions, ensuring sensitive data receives \
                      appropriate controls (encryption, access restrictions, logging, \
                      retention policies) based on its sensitivity level.",
        domain: "DataProtection",
        evaluation: "Check that the classification approach identifying sensitive data \
                     types — PII, PHI, financial data, confidential business data — is \
                     specified, that the document states how classification is performed \
                     (automated scanning, manual tagging or a hybrid), and that the \
                     classification result drives the encryption, access restriction, \
                     logging and retention controls applied at each sensitivity level.",
        remediation: Some(
            "State the data classification approach the workload uses, how each sensitive \
             data type is identified and distinguished from non-sensitive data, and which \
             protection controls a given sensitivity level receives.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-remediation-with-oversight-architecture",
        description: "Architecture documents must define how security findings are \
                      remediated automatically and where human oversight is required. The \
                      design must specify which findings are remediated automatically and \
                      the action each one triggers. The architecture must demonstrate the \
                      guardrails that prevent an automated action from causing harm and \
                      the findings that require approval before acting. The design must \
                      show the record each automated action leaves.",
        domain: "IncidentResponse",
        evaluation: "Check that automated remediations are enumerated with their actions \
                     and guardrails, that risky actions require approval, and that each \
                     action is recorded.",
        remediation: Some(
            "Automate the remediation of the findings whose action is safe, guard it, \
             require approval for the rest, and record every action taken.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-security-testing-architecture",
        description: "Architecture documents must define how security testing is automated \
                      and run as part of the workload's delivery process. The design must \
                      specify the static, dependency, secret, configuration and dynamic \
                      tests that run and where in the pipeline each runs. The architecture \
                      must demonstrate which findings stop a release. The design must show \
                      how the test suite is kept current with the threats the workload \
                      faces.",
        domain: "ApplicationSecurity",
        evaluation: "Check that static, dependency, secret, configuration and dynamic \
                     tests run in the pipeline, that defined findings block the release, \
                     and that the suite is kept current.",
        remediation: Some(
            "Add the static, dependency, secret, configuration and dynamic security tests \
             to the pipeline, and block a release on the findings that matter.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-threat-intelligence-integration",
        description: "Architecture documents must define how threat intelligence is \
                      integrated into the workload's detection and response automatically. \
                      The design must specify the intelligence sources consumed and how \
                      indicators are matched against the workload's telemetry and \
                      configuration. The architecture must demonstrate how a match raises \
                      a finding or triggers a protective action. The design must show how \
                      stale intelligence is retired.",
        domain: "Detection",
        evaluation: "Check that threat intelligence sources are consumed automatically, \
                     matched against telemetry and configuration, acted on, and retired \
                     when stale.",
        remediation: Some(
            "Consume threat intelligence automatically, match it against the workload's \
             telemetry and configuration, act on a match, and retire stale indicators.",
        ),
    },
    AwsManagedRequirement {
        name: "automated-vulnerability-management-architecture",
        description: "Architecture documents must define how vulnerability management is \
                      made continuous and automated across the workload's compute, images, \
                      dependencies and infrastructure. The design must specify how \
                      components are discovered and scanned without being enrolled by hand \
                      and how findings are deduplicated and assigned. The architecture \
                      must demonstrate the remediation windows by severity. The design \
                      must show how patching or redeployment is driven automatically.",
        domain: "InfrastructureProtection",
        evaluation: "Check that components are discovered and scanned automatically, that \
                     findings are deduplicated and assigned, and that patching or \
                     redeployment runs inside the severity windows.",
        remediation: Some(
            "Discover and scan every component automatically, assign the findings, and \
             drive patching or redeployment inside the window for each severity.",
        ),
    },
    AwsManagedRequirement {
        name: "automation-first-operational-access-architecture",
        description: "Architecture documents must define how operational tasks are \
                      performed through automation rather than through interactive access \
                      to running components. The design must specify the automated paths \
                      operators use. The architecture must demonstrate that interactive \
                      access is not required for routine work. The design must show the \
                      break-glass path that remains, the approval it needs, the time it is \
                      limited to, and the record it produces.",
        domain: "IdentityAndAccessManagement",
        evaluation: "Check that routine operations run through automation, that interactive \
                     access is not needed for them, and that the break-glass path is \
                     approved, time-bound and recorded.",
        remediation: Some(
            "Move routine operations into automation, remove standing interactive access, \
             and leave a break-glass path that is approved, time-bound and recorded.",
        ),
    },
    AwsManagedRequirement {
        name: "code-review-process-architecture",
        description: "Architecture documents must define how changes to the workload's code \
                      are reviewed before they are merged, with security in the scope of \
                      the review. The design must specify who may review, what the review \
                      must consider, and the automated checks that run alongside it. The \
                      architecture must demonstrate which changes require more than one \
                      reviewer. The design must show how a change is prevented from \
                      reaching a protected branch without review.",
        domain: "ApplicationSecurity",
        evaluation: "Check that merges require review by a permitted reviewer with \
                     security in scope, that automated checks run with it, and that an \
                     unreviewed change cannot reach a protected branch.",
        remediation: Some(
            "Require review with security in scope before a merge, run the automated \
             checks alongside it, and protect the branch against an unreviewed change.",
        ),
    },
    AwsManagedRequirement {
        name: "compliance-framework-control-mapping",
        description: "Architecture documents must define how the workload's controls map to \
                      the compliance frameworks it is held to, so that an obligation can \
                      be traced to the mechanism that satisfies it. The design must specify \
                      the mapping and the evidence each control produces. The architecture \
                      must demonstrate that the mapping is kept current as the architecture \
                      changes. The design must show the obligations no control yet \
                      satisfies.",
        domain: "SecurityFoundations",
        evaluation: "Check that a current mapping from obligations to controls and their \
                     evidence exists and that unsatisfied obligations are listed.",
        remediation: Some(
            "Map each compliance obligation to the control and evidence that satisfy it, \
             keep the mapping current, and list what is still unsatisfied.",
        ),
    },
    AwsManagedRequirement {
        name: "comprehensive-security-logging-architecture",
        description: "Architecture documents must define how security-relevant activity is \
                      logged from every layer into a place it can be analyzed from. The \
                      design must specify the sources — API activity, identity, network \
                      flow, application and data access — and how the records are \
                      centralized. The architecture must demonstrate that the records are \
                      protected from the accounts that produce them and retained for their \
                      stated period. The design must show that they are queryable with the \
                      fields an investigation needs.",
        domain: "Detection",
        evaluation: "Check that each layer's log sources are centralized, protected from \
                     the producing accounts, retained as stated, and queryable on the \
                     fields an investigation needs.",
        remediation: Some(
            "Centralize the log sources of every layer into a destination the producing \
             accounts cannot alter, with the retention and the query fields an \
             investigation needs.",
        ),
    },
    AwsManagedRequirement {
        name: "controlled-cross-account-access-architecture",
        description: "Architecture documents must define how access that crosses an account \
                      boundary is made explicit, scoped and observable. The design must \
                      specify each cross-account path, the role assumed and the trust \
                      policy that permits it. The architecture must demonstrate the \
                      conditions constraining it and the external identifiers or \
                      confused-deputy protections applied. The design must show the logging \
                      that records each use.",
        domain: "IdentityAndAccessManagement",
        evaluation: "Check that each cross-account path names its role, trust policy and \
                     conditions, carries confused-deputy protection, and is logged on \
                     use.",
        remediation: Some(
            "Make each cross-account path an explicit role with a scoped trust policy and \
             conditions, add confused-deputy protection, and log every assumption.",
        ),
    },
    AwsManagedRequirement {
        name: "data-at-rest-access-control-architecture",
        description: "Architecture documents must define how access to data at rest is \
                      controlled by the identity reaching it as well as by the encryption \
                      protecting it. The design must specify the resource and identity \
                      policies governing each store and the conditions they enforce. The \
                      architecture must demonstrate the separation between the principals \
                      that may read the data and those that may administer the store. The \
                      design must show how a grant that widens access unexpectedly is \
                      detected.",
        domain: "DataProtection",
        evaluation: "Check that each store's resource and identity policies scope access by \
                     condition, that reading and administering are separated, and that a \
                     widening grant is detected.",
        remediation: Some(
            "Scope each store's resource and identity policies with conditions, separate \
             the read and administer principals, and alert on a grant that widens access.",
        ),
    },
    AwsManagedRequirement {
        name: "data-classification-and-tagging-architecture",
        description: "Architecture documents must define how data and the resources \
                      holding it carry a classification that automation can act on. The \
                      design must specify the classification levels and the tags or \
                      metadata that express them. The architecture must demonstrate that \
                      every data-bearing resource carries one. The design must show the \
                      controls — access, encryption, retention, monitoring — that are \
                      selected from the tag.",
        domain: "DataProtection",
        evaluation: "Check that the classification levels are defined, that every \
                     data-bearing resource is tagged with one, and that the tag selects \
                     the controls applied to it.",
        remediation: Some(
            "Define the classification levels, tag every data-bearing resource, and drive \
             the access, encryption, retention and monitoring controls from the tag.",
        ),
    },
    AwsManagedRequirement {
        name: "data-lifecycle-management-architecture",
        description: "Architecture documents must define how data is managed through a \
                      defined lifecycle from creation to deletion. The design must specify \
                      the stages data passes through and the storage class and protection \
                      applied at each. The architecture must demonstrate the retention and \
                      expiry rules by classification. The design must show the mechanism \
                      that moves or deletes data when a rule is met rather than relying on \
                      a manual task.",
        domain: "DataProtection",
        evaluation: "Check that the lifecycle stages, their protection and the retention \
                     rules by classification are defined, and that transitions and \
                     deletions run automatically.",
        remediation: Some(
            "Define the data lifecycle stages with their protection and retention by \
             classification, and automate the transitions and deletions it requires.",
        ),
    },
    AwsManagedRequirement {
        name: "encryption-at-rest-enforcement-architecture",
        description: "Architecture documents must define how encryption at rest is \
                      enforced by the architecture rather than left to each resource's \
                      default. The design must specify the keys used for each store and \
                      the policies or guardrails that prevent an unencrypted store being \
                      created. The architecture must demonstrate the detection of one that \
                      already exists. The design must show the separation between the \
                      principals using a key and those administering it.",
        domain: "DataProtection",
        evaluation: "Check that a guardrail prevents an unencrypted store being created, \
                     that existing ones are detected, and that key use and key \
                     administration are held by different principals.",
        remediation: Some(
            "Add a guardrail that refuses an unencrypted store, remediate the ones that \
             exist, and separate the principals that use a key from those that administer \
             it.",
        ),
    },
    AwsManagedRequirement {
        name: "encryption-in-transit-enforcement-architecture",
        description: "Architecture documents must define how encryption in transit is \
                      enforced everywhere data moves, including between internal \
                      components. The design must specify the protocol versions and cipher \
                      suites permitted and how plaintext paths are prevented rather than \
                      merely discouraged. The architecture must demonstrate how \
                      certificates are validated by both ends where that applies. The \
                      design must show how a non-conforming connection is detected and \
                      refused.",
        domain: "DataProtection",
        evaluation: "Check that internal and external traffic negotiates a permitted \
                     protocol and cipher, that plaintext paths are refused rather than \
                     discouraged, and that certificates are validated.",
        remediation: Some(
            "Require the permitted protocol versions and ciphers on every path, including \
             internal ones, validate certificates, and refuse what cannot negotiate them.",
        ),
    },
    AwsManagedRequirement {
        name: "fine-grained-traffic-flow-control-architecture",
        description: "Architecture documents must define how traffic between the \
                      workload's components is controlled at the granularity of the flows \
                      they actually need. The design must specify each permitted flow with \
                      its port, protocol and direction. The architecture must demonstrate \
                      the mechanism enforcing it close to the component rather than only \
                      at the perimeter, with the rest defaulting to deny. The design must \
                      show how the rules are derived and kept current.",
        domain: "InfrastructureProtection",
        evaluation: "Check that each permitted flow is documented by port, protocol and \
                     direction, enforced close to the component, and that everything else \
                     is denied.",
        remediation: Some(
            "Document the flows each component needs and enforce them next to the \
             component, defaulting everything else to deny.",
        ),
    },
    AwsManagedRequirement {
        name: "incident-management-plan-architecture",
        description: "Architecture documents must define the incident management plan the \
                      workload's architecture supports. The design must specify the \
                      incident types anticipated, the roles and escalation path, and the \
                      tooling and access responders use. The architecture must demonstrate \
                      the communication plan. The design must show the architectural \
                      features — isolation points, forensic copies, deployable fixes — that \
                      each response step relies on.",
        domain: "IncidentResponse",
        evaluation: "Check that the plan names the incident types, roles, escalation, \
                     tooling and communications, and that the architecture provides the \
                     isolation, forensic and deployment features each step needs.",
        remediation: Some(
            "Write the incident management plan and build the isolation points, forensic \
             copies and deployment paths its steps depend on.",
        ),
    },
    AwsManagedRequirement {
        name: "layered-network-segmentation-architecture",
        description: "Architecture documents must define how the network is segmented into \
                      layers so that reaching one component does not grant reach to the \
                      rest. The design must specify the segments and their trust \
                      relationships and the controls between them. The architecture must \
                      demonstrate the placement of each component in a segment appropriate \
                      to its exposure. The design must show the absence of a path from the \
                      most exposed layer to the most sensitive one.",
        domain: "InfrastructureProtection",
        evaluation: "Check that components sit in segments matching their exposure, that \
                     controls sit between segments, and that no path runs from the most \
                     exposed to the most sensitive layer.",
        remediation: Some(
            "Group components into segments by exposure, control the traffic between them, \
             and remove any direct path from the exposed layer to the sensitive one.",
        ),
    },
    AwsManagedRequirement {
        name: "least-privilege-permission-architecture",
        description: "Architecture documents must define how permissions are designed to \
                      the least privilege each identity needs, in a form a reviewer can \
                      judge. The design must specify how policies are scoped to actions, \
                      resources and conditions and how they are generated or validated \
                      from observed usage. The architecture must demonstrate how unused \
                      permissions are found and removed. The design must show the \
                      guardrail that caps what any grant can reach.",
        domain: "IdentityAndAccessManagement",
        evaluation: "Check that policies are scoped by action, resource and condition, \
                     validated against observed usage, pruned of unused permissions, and \
                     capped by a guardrail.",
        remediation: Some(
            "Scope every policy by action, resource and condition, prune the permissions \
             nothing exercises, and cap the whole with a permission guardrail.",
        ),
    },
    AwsManagedRequirement {
        name: "secrets-management-architecture",
        description: "Architecture documents must define how the secrets the workload \
                      needs are held in a managed secret store and never in source, images \
                      or configuration. The design must specify how a secret is created, \
                      who and what may read it, and how it is retrieved at run time. The \
                      architecture must demonstrate rotation without an outage and the \
                      logging of each use. The design must show how a committed or leaked \
                      secret is detected and revoked.",
        domain: "IdentityAndAccessManagement",
        evaluation: "Check that secrets live in a managed store, are read at run time by \
                     scoped identities, are rotated without an outage, are logged on use, \
                     and that a leaked one is detected and revoked.",
        remediation: Some(
            "Move every secret into a managed store, read it at run time under a scoped \
             identity, rotate it without an outage, and scan for and revoke leaked ones.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-key-management-architecture",
        description: "Architecture documents must define how cryptographic keys are \
                      managed by a dedicated key management service under policies that \
                      constrain their use. The design must specify the keys the workload \
                      holds and the purpose and scope of each. The architecture must \
                      demonstrate the policy limiting which principals may use and which \
                      may administer a key, and the rotation applied. The design must show \
                      the separation that prevents one identity both using a key and \
                      changing its policy.",
        domain: "DataProtection",
        evaluation: "Check that each key has a stated purpose, a policy scoping its users \
                     and administrators separately, and a rotation schedule.",
        remediation: Some(
            "Hold the workload's keys in a key management service, scope each key's policy \
             to its users and administrators separately, and enable rotation.",
        ),
    },
    AwsManagedRequirement {
        name: "secure-third-party-access-architecture",
        description: "Architecture documents must define how access granted to third \
                      parties is scoped, time-bound and observable. The design must specify \
                      each third party, the resources it reaches, and the identity and \
                      credentials it uses. The architecture must demonstrate the conditions \
                      and the duration applied and the approval behind the grant. The \
                      design must show the logging and review that record how the access is \
                      used and when it should end.",
        domain: "IdentityAndAccessManagement",
        evaluation: "Check that each third-party grant names its resources, identity, \
                     conditions, duration and approval, and that its use is logged and \
                     reviewed.",
        remediation: Some(
            "Give each third party a scoped, time-bound identity with recorded approval, \
             and log and review how the access is used.",
        ),
    },
    AwsManagedRequirement {
        name: "security-design-principles-integration",
        description: "Architecture documents must define how the architecture applies the \
                      security design principles the framework sets out — a strong \
                      identity foundation, traceability, security at every layer, \
                      automation of security best practice, protection of data in transit \
                      and at rest, keeping people away from data, and preparation for \
                      security events. The design must specify, principle by principle, the \
                      mechanisms that implement it. The architecture must demonstrate the \
                      decisions where a principle was traded off, with the reason for each \
                      trade-off. The design must show that no principle is left without a \
                      mechanism or a recorded exception.",
        domain: "SecurityFoundations",
        evaluation: "Check that the design names the mechanisms implementing each security \
                     design principle and records the reason for every trade-off against \
                     one.",
        remediation: Some(
            "Walk the architecture against each security design principle, name the \
             mechanism that implements it, and record the reason for any trade-off.",
        ),
    },
    AwsManagedRequirement {
        name: "sensitivity-based-data-protection-architecture",
        description: "Architecture documents must define how the protection applied to \
                      data follows its sensitivity. The design must specify the sensitivity \
                      levels in use and the encryption, access control, masking or \
                      tokenization, logging and retention required at each. The \
                      architecture must demonstrate the mechanism that applies the right \
                      set to a store or a flow from its recorded classification rather \
                      than by convention. The design must show how a store protected below \
                      its classification is detected.",
        domain: "DataProtection",
        evaluation: "Check that each sensitivity level names the protection it requires and \
                     that a store or flow receives that set from its recorded \
                     classification.",
        remediation: Some(
            "Define the protection each sensitivity level requires and apply it to a store \
             or flow from its recorded classification.",
        ),
    },
    AwsManagedRequirement {
        name: "shared-responsibility-model-documentation",
        description: "Architecture documents must define the split of security \
                      responsibility between the cloud provider, the platform teams and \
                      the workload team. The design must specify, for each layer the \
                      workload is built on, which party operates the control, which party \
                      configures it and which party verifies it. The architecture must \
                      demonstrate that the split is agreed by the parties it names. The \
                      design must show the responsibilities no party has yet accepted.",
        domain: "SecurityFoundations",
        evaluation: "Check that each layer records who operates, configures and verifies \
                     its controls, and that unaccepted responsibilities are listed.",
        remediation: Some(
            "Document, per layer, who operates, configures and verifies each control, and \
             assign the responsibilities nobody has accepted.",
        ),
    },
    AwsManagedRequirement {
        name: "software-integrity-validation-architecture",
        description: "Architecture documents must define how the integrity of the software \
                      the workload runs is validated before it is executed and verifiable \
                      afterwards. The design must specify how artifacts are signed and how \
                      signatures and provenance are verified at deployment. The \
                      architecture must demonstrate how an unsigned or unverified artifact \
                      is refused. The design must show how the inventory of what is running \
                      can be checked against what was built.",
        domain: "ApplicationSecurity",
        evaluation: "Check that artifacts are signed, that deployment verifies signature \
                     and provenance and refuses what fails, and that running software can \
                     be reconciled with the build.",
        remediation: Some(
            "Sign build artifacts, verify signature and provenance at deployment, refuse \
             what fails, and reconcile the running inventory with the build record.",
        ),
    },
    AwsManagedRequirement {
        name: "systematic-threat-modeling-in-design",
        description: "Architecture documents must define how threat modeling is made a \
                      systematic part of designing and changing the workload. The design \
                      must specify the method used, who takes part, and the assets, entry \
                      points and trust boundaries considered. The architecture must \
                      demonstrate the threats identified with the mitigation chosen for \
                      each. The design must show the trigger that causes the model to be \
                      revisited when the workload changes.",
        domain: "SecurityFoundations",
        evaluation: "Check that a threat model exists with its method, participants, \
                     assets, entry points and trust boundaries, that each threat carries a \
                     mitigation, and that change revisits it.",
        remediation: Some(
            "Threat model the workload with a stated method, record the threats and their \
             mitigations, and revisit the model when the design changes.",
        ),
    },
    AwsManagedRequirement {
        name: "temporary-credentials-architecture",
        description: "Architecture documents must define how identities use temporary \
                      credentials rather than long-lived ones. The design must specify how \
                      human and workload identities obtain short-lived credentials and the \
                      lifetime and scope each is issued with. The architecture must \
                      demonstrate the elimination of static keys wherever it is possible. \
                      The design must show the controls and monitoring over any long-lived \
                      credential that remains.",
        domain: "IdentityAndAccessManagement",
        evaluation: "Check that human and workload identities obtain short-lived \
                     credentials with a stated lifetime and scope, and that any remaining \
                     static key is justified and monitored.",
        remediation: Some(
            "Issue short-lived credentials to human and workload identities, remove the \
             static keys that are no longer needed, and monitor the ones that remain.",
        ),
    },
    AwsManagedRequirement {
        name: "traffic-inspection-architecture",
        description: "Architecture documents must define how traffic entering, leaving and \
                      crossing the workload is made inspectable. The design must specify \
                      where inspection occurs and the protocols and content it can see. The \
                      architecture must demonstrate how encrypted traffic is handled where \
                      inspection is required and the detections the inspection feeds. The \
                      design must show the controls protecting the inspection points and \
                      the data they hold.",
        domain: "InfrastructureProtection",
        evaluation: "Check that inspection points cover ingress, egress and internal \
                     traffic, that encrypted traffic is handled deliberately, and that the \
                     inspection points and their data are protected.",
        remediation: Some(
            "Place inspection on the ingress, egress and internal paths, decide how \
             encrypted traffic is handled, and protect the inspection points and what they \
             capture.",
        ),
    },
];
