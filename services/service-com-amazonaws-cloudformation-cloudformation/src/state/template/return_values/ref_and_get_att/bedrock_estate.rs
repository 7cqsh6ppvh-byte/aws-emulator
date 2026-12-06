// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for one of the Amazon Bedrock ESTATE's resources and what `Fn::GetAtt`
//! reads off it: the guardrail of Amazon Bedrock's own control plane, the flow, the knowledge
//! base and the data source of Amazon Bedrock Agent's build-time plane, the session of its
//! RUNTIME plane, the application inference profile of Amazon Bedrock's own plane, and the three
//! resources of Amazon Bedrock Data Automation's build-time plane. One concern of [`super`],
//! carried here so that family's rows live together and the table they came out of stays well
//! inside the line bound this project holds a file to — and so the stack frame of that one
//! enormous `match` carries the locals of these nine rows only when one of them is taken.
//!
//! (The four AUTHORING rows of the same estate — a prompt, its version, a flow's version and a
//! flow's alias — are in a file of their own beside this one,
//! [`super::bedrock_authoring`].)
//!
//! Source for each row: the AWS CloudFormation resource and property type reference's own
//! "Return values" section for the type, read against the owning service's model for the FORM of
//! each identifier and ARN. Every identifier here is a STAND-IN: each of those services MINTS
//! the identity its create answers, so what a reference is resolved against until the create has
//! answered is computed here and [`crate::state::provisioning`] then re-points it — and the
//! values built around it — at what the create really answered.

use super::*;

/// What `Ref` returns for a resource of one of these nine types, and what `Fn::GetAtt` reads off
/// it.
///
/// `attributes` is the map the caller is building for the resource, so this adds to the one map
/// every row of the table adds to.
pub(super) fn row(
    declared: &DeclaredResource,
    name: &str,
    scope: &Scope<'_>,
    budget: &mut Budget,
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    let region = scope.stack.region;
    let resource_type = declared.resource_type.as_str();
    let properties = &declared.properties;
    match resource_type {
        // Amazon Bedrock's own control plane: the guardrail an `AWS::Bedrock::Guardrail`
        // declares. "Ref returns the guardrail ARN" (the type's primary identifier);
        // Fn::GetAtt: GuardrailId, GuardrailArn, Version. Amazon Bedrock MINTS the id —
        // `CreateGuardrail` answers a `guardrailId` of `^[a-z0-9]+$`, which is what every
        // guardrail API takes as its `guardrailIdentifier` and which the guardrail's NAME
        // (`^[0-9a-zA-Z-_]+$`) is not — so the values here are STAND-INS of the forms that
        // service's own model fixes, and `super::provisioning` re-points them at what the
        // create really answered ([`super::provisioner::Provisioner::BedrockGuardrail`]).
        // The create opens the guardrail's `DRAFT` revision (`version` is `^DRAFT$`), which
        // is the version a freshly created guardrail carries.
        BEDROCK_GUARDRAIL => {
            let id = service_assigned_label(
                BEDROCK_GUARDRAIL_ID_SALT,
                name,
                BEDROCK_GUARDRAIL_ID_DIGITS,
            );
            let arn = ::emulator_server::emulator_arn(
                BEDROCK_ARN_NAMESPACE,
                region,
                &format!("guardrail/{id}"),
            );
            attributes.insert("GuardrailId".to_string(), id);
            attributes.insert("GuardrailArn".to_string(), arn.clone());
            attributes.insert(
                "Version".to_string(),
                BEDROCK_GUARDRAIL_DRAFT_VERSION.to_string(),
            );
            (arn, attributes)
        }
        // Amazon Bedrock Agent's build-time control plane: the FLOW an `AWS::Bedrock::Flow`
        // declares. "Ref returns the flow ARN" (the type's primary identifier); `Fn::GetAtt`
        // reads `Arn`, `Id`, `Status`, `Version`, `CreatedAt` and `UpdatedAt`. That service
        // MINTS the id — `CreateFlow` answers an `id` of `^[0-9a-zA-Z]{10}$`, which no name
        // CloudFormation decides satisfies — and the ARN around it, so the values here are
        // STAND-INS of the forms that service's own model fixes and `super::provisioning`
        // re-points them at what the create really answered
        // ([`super::provisioner::Provisioner::BedrockFlow`]). The version a created flow
        // carries is its working copy (`version` is `^DRAFT$`); its status and the two
        // instants are that service's to report and reach the resource off its create's own
        // answer rather than being computed here.
        BEDROCK_FLOW => {
            let id = service_assigned_label(BEDROCK_FLOW_ID_SALT, name, BEDROCK_FLOW_ID_DIGITS);
            let arn = ::emulator_server::emulator_arn(
                BEDROCK_ARN_NAMESPACE,
                region,
                &format!("{BEDROCK_FLOW_PATH}/{id}"),
            );
            attributes.insert("Arn".to_string(), arn.clone());
            attributes.insert("Id".to_string(), id);
            attributes.insert(
                "Version".to_string(),
                BEDROCK_FLOW_DRAFT_VERSION.to_string(),
            );
            (arn, attributes)
        }
        // Amazon Bedrock Agent's build-time control plane: the knowledge base an
        // `AWS::Bedrock::KnowledgeBase` declares. "Ref returns the knowledge base ID" (the
        // type's primary identifier); Fn::GetAtt reads `KnowledgeBaseId`,
        // `KnowledgeBaseArn`, `Status`, `CreatedAt` and `UpdatedAt`. That service MINTS the
        // id — `CreateKnowledgeBase` answers a `knowledgeBaseId` of `^[0-9a-zA-Z]{10}$`,
        // which is what every knowledge-base API takes and which the knowledge base's NAME
        // (`^([0-9a-zA-Z][_-]?){1,100}$`) is not — so the two values here are STAND-INS of
        // the forms that service's own model fixes, and `super::provisioning` re-points them
        // at what the create really answered
        // ([`super::provisioner::Provisioner::BedrockKnowledgeBase`]). The status and the two
        // instants are that service's to report and are not computed here: they reach the
        // resource off its create's own answer.
        BEDROCK_KNOWLEDGE_BASE => {
            let id = service_assigned_label(
                BEDROCK_KNOWLEDGE_BASE_ID_SALT,
                name,
                BEDROCK_KNOWLEDGE_BASE_ID_DIGITS,
            );
            attributes.insert(
                "KnowledgeBaseArn".to_string(),
                ::emulator_server::emulator_arn(
                    BEDROCK_ARN_NAMESPACE,
                    region,
                    &format!("knowledge-base/{id}"),
                ),
            );
            attributes.insert("KnowledgeBaseId".to_string(), id.clone());
            (id, attributes)
        }
        // Amazon Bedrock Agent's build-time control plane: the data source an
        // `AWS::Bedrock::DataSource` attaches to one of those knowledge bases. The type's
        // primary identifier is the PAIR `<KnowledgeBaseId>|<DataSourceId>`, which is what
        // `Ref` returns; `Fn::GetAtt` reads `DataSourceId` beside the data source's status and
        // the two instants. That service MINTS the id — `CreateDataSource` answers a
        // `dataSourceId` of `^[0-9a-zA-Z]{10}$`, which is what `GetDataSource`,
        // `UpdateDataSource`, `DeleteDataSource` and `StartIngestionJob` each take and which
        // the data source's NAME (`^([0-9a-zA-Z][_-]?){1,100}$`) is not — so the id here is a
        // STAND-IN of the form that service's own model fixes, and `super::provisioning`
        // re-points it and the identity built around it at what the create really answered
        // ([`super::provisioner::Provisioner::BedrockDataSource`]). The knowledge base half is
        // the declaration's own, resolved through the template's intrinsics, so a `Ref` to a
        // knowledge base of the same stack carries the id that service minted for it by the
        // time the create is made. The status and the two instants are that service's to
        // report and are not computed here: they reach the resource off its create's own
        // answer, exactly as a knowledge base's do.
        BEDROCK_DATA_SOURCE => {
            let data_source_id = service_assigned_label(
                BEDROCK_DATA_SOURCE_ID_SALT,
                name,
                BEDROCK_DATA_SOURCE_ID_DIGITS,
            );
            let knowledge_base_id = properties
                .get(BEDROCK_DATA_SOURCE_KNOWLEDGE_BASE_ID_PROPERTY)
                .and_then(|value| text(value, scope, 0, budget))
                .unwrap_or_default();
            attributes.insert(
                BEDROCK_DATA_SOURCE_ID_ATTRIBUTE.to_string(),
                data_source_id.clone(),
            );
            (
                bedrock_data_source_identity(&knowledge_base_id, &data_source_id),
                attributes,
            )
        }
        // Amazon Bedrock Agent's RUNTIME plane: the session an `AWS::Bedrock::Session`
        // declares. `Ref` returns the session ARN (the type's primary identifier); `Fn::GetAtt`
        // reads that ARN and the `SessionId` that service minted. `CreateSession` takes no
        // identifier at all — the declaration states the encryption key, the metadata and the
        // tags — and answers the `sessionId` it drew (a UUID) with the `session/<uuid>` ARN
        // built around it, so the two values here are STAND-INS of the forms that service's own
        // model fixes and `super::provisioning` re-points them at what the create really
        // answered ([`super::provisioner::Provisioner::BedrockSession`]). The session's status
        // and the two instants it keeps are that service's to report and reach the resource off
        // its create's own answer rather than being computed here.
        BEDROCK_SESSION => {
            let session_id = generated_uuid(resource_type, name);
            let arn = ::emulator_server::emulator_arn(
                BEDROCK_ARN_NAMESPACE,
                region,
                &format!("{BEDROCK_SESSION_PATH}/{session_id}"),
            );
            attributes.insert(
                BEDROCK_SESSION_ARN_ATTRIBUTE.to_string(),
                arn.clone(),
            );
            attributes.insert(BEDROCK_SESSION_ID_ATTRIBUTE.to_string(), session_id);
            (arn, attributes)
        }
        // Amazon Bedrock's own control plane: the application inference profile an
        // `AWS::Bedrock::ApplicationInferenceProfile` declares. `Ref` returns the profile's
        // identifier — the ARN, the type's primary identifier — which `Fn::GetAtt` reads
        // beside the `InferenceProfileId` inside it. `CreateInferenceProfile` takes the
        // profile's NAME and its model source and answers the `inferenceProfileArn` IT minted,
        // whose resource segment carries an id of that service's own
        // (`InferenceProfileId`: `^[a-zA-Z0-9-:.]+$`), so the two values here are STAND-INS of
        // those forms and `super::provisioning` re-points them at what the create really
        // answered
        // ([`super::provisioner::Provisioner::BedrockApplicationInferenceProfile`]). The
        // profile's status, its type and the two instants it keeps are that service's to
        // report and reach the resource off its own read of the profile rather than being
        // computed here.
        BEDROCK_APPLICATION_INFERENCE_PROFILE => {
            let profile_id = service_assigned_label(
                BEDROCK_INFERENCE_PROFILE_ID_SALT,
                name,
                BEDROCK_INFERENCE_PROFILE_ID_DIGITS,
            );
            let arn = ::emulator_server::emulator_arn(
                BEDROCK_ARN_NAMESPACE,
                region,
                &format!("{BEDROCK_APPLICATION_INFERENCE_PROFILE_PATH}/{profile_id}"),
            );
            attributes.insert(
                BEDROCK_INFERENCE_PROFILE_ARN_ATTRIBUTE.to_string(),
                arn.clone(),
            );
            attributes.insert(
                BEDROCK_INFERENCE_PROFILE_ID_ATTRIBUTE.to_string(),
                profile_id,
            );
            (arn, attributes)
        }
        // Amazon Bedrock Data Automation's build-time control plane: the blueprint, the data
        // automation project and the data automation library a template declares. `Ref` returns
        // each resource's ARN (the type's primary identifier), which `Fn::GetAtt` reads beside
        // the status and the instants that service keeps. Every one of those creates takes the
        // resource's NAME and answers the ARN IT minted — the resource segment carries 12 to 36
        // characters of `[a-zA-Z0-9-]` that service drew, which no name CloudFormation decides
        // is — so the value here is a STAND-IN of that form and `super::provisioning` re-points
        // it at the ARN the create really answered
        // ([`super::provisioner::Provisioner::BedrockDataAutomation`]). The status and the
        // instants are that service's to report and reach the resource off its create's own
        // answer rather than being computed here.
        BEDROCK_BLUEPRINT | BEDROCK_DATA_AUTOMATION_PROJECT | BEDROCK_DATA_AUTOMATION_LIBRARY => {
            let (path, salt, attribute) = match resource_type {
                BEDROCK_BLUEPRINT => (BLUEPRINT_PATH, BLUEPRINT_ID_SALT, BLUEPRINT_ARN_ATTRIBUTE),
                BEDROCK_DATA_AUTOMATION_PROJECT => (
                    DATA_AUTOMATION_PROJECT_PATH,
                    DATA_AUTOMATION_PROJECT_ID_SALT,
                    PROJECT_ARN_ATTRIBUTE,
                ),
                _ => (
                    DATA_AUTOMATION_LIBRARY_PATH,
                    DATA_AUTOMATION_LIBRARY_ID_SALT,
                    LIBRARY_ARN_ATTRIBUTE,
                ),
            };
            let id = service_assigned_label(salt, name, BEDROCK_DATA_AUTOMATION_ID_DIGITS);
            let arn = ::emulator_server::emulator_arn(
                BEDROCK_ARN_NAMESPACE,
                region,
                &format!("{path}/{id}"),
            );
            attributes.insert(attribute.to_string(), arn.clone());
            (arn, attributes)
        }
        // No other type reaches this file: the table's own arm names these nine.
        _ => (name.to_string(), attributes),
    }
}
