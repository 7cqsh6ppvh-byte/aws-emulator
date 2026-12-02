// SPDX-License-Identifier: CC0-1.0

//! Publishing a component version FROM a Lambda function version: the recipe IoT Greengrass
//! derives for it, and where the facts in that recipe come from.
//!
//! `CreateComponentVersion` takes either an `inlineRecipe` — a document the caller wrote,
//! read by [`super::parse_recipe`] — or a `lambdaFunction`, which names "the ARN of the
//! Lambda function. The ARN must include the version of the function to import"
//! (`LambdaFunctionRecipeSource$lambdaArn`). The second form carries no recipe at all: the
//! service WRITES one from the function the ARN names, which is why everything this module
//! reports about that function is read from the service that OWNS it rather than derived
//! here. Nothing but the request and that service's own answer decides what is published.
//!
//! The question is put over the emulator's in-process transport
//! (`OperationContext::callback`), through the reader the Lambda model binds for one
//! function version — `GetFunctionConfiguration` (`GET
//! /2015-03-31/functions/{FunctionName}/configuration`, whose `FunctionName` takes a
//! "Function ARN … [with a] `[:qualifier]`") — and signed the way every in-process caller
//! signs ([`::service_common::in_process_sigv4`]). So the name, the version, the handler,
//! the runtime, the description and the deployment package's digest a published component
//! reports are that service's values, and the two cannot disagree about a function any more
//! than two readers of one store can.
//!
//! Two outcomes are told apart, because they are client-visible as different things:
//!
//! * that service ANSWERED that it holds no such function version — the request named a
//!   version nobody published, a function nobody created, or one of another Region — which
//!   is a bad request, refused with nothing stored
//!   ([`LambdaImportFailure::NoSuchVersion`]);
//! * the question could not be put or its answer could not be read, which is a fact about
//!   this process rather than about the request ([`LambdaImportFailure::Unreachable`]), and
//!   is reported as the server failure it is.
//!
//! An ARN that names no importable function version at all is refused HERE, before any
//! question is put: a value that is not a Lambda function ARN carrying a published version
//! number names no version to import, and the component version a request that states none
//! gets is `<function version>.0.0`, which only a version number spells.

use ::smithy_server_runtime::OperationContext;

use super::*;
use crate::ops::types::LambdaFunctionRecipeSource;

/// Lambda's signing name, which is what routes the in-process call to its own handlers, and
/// the host its endpoint is addressed on (that model's `sigv4Name`). It speaks `restJson1`.
const LAMBDA: &str = "lambda";

/// The URI space the Lambda model binds its function readers under
/// (`GetFunctionConfiguration`: `GET /2015-03-31/functions/{FunctionName}/configuration`).
const FUNCTIONS_SPACE: &str = "/2015-03-31/functions";

/// The tail of that reader's URI, after the function the request addresses.
const CONFIGURATION_SUFFIX: &str = "/configuration";

/// The resource-type prefix a function ARN writes before the function's name
/// (`arn:<partition>:lambda:<region>:<account>:function:<name>:<version>`).
const FUNCTION_RESOURCE_PREFIX: &str = "function:";

/// The status that service answers for a function or version it holds no record of
/// (`GetFunctionConfiguration` models `ResourceNotFoundException` with `httpError` 404).
const NOT_FOUND_STATUS: u16 = 404;

/// The members of an answered function configuration this import reads.
const FUNCTION_NAME_MEMBER: &str = "FunctionName";
const VERSION_MEMBER: &str = "Version";
const HANDLER_MEMBER: &str = "Handler";
const RUNTIME_MEMBER: &str = "Runtime";
const DESCRIPTION_MEMBER: &str = "Description";
const CODE_SHA256_MEMBER: &str = "CodeSha256";

/// The `ComponentType` IoT Greengrass assigns a component version generated from a Lambda
/// function, and the value it writes into the recipe document it stores — the counterpart of
/// [`super::COMPONENT_TYPE_GENERIC`], which is the type a recipe create gets.
pub const COMPONENT_TYPE_LAMBDA: &str = "aws.greengrass.lambda";

/// The recipe-format version a derived recipe declares: the one the IoT Greengrass component
/// recipe reference publishes.
const RECIPE_FORMAT_VERSION: &str = "2020-01-25";

/// The publisher of a component the service generated from a Lambda function: the service
/// that owns the function it was generated from, not the account that asked for it.
const LAMBDA_PUBLISHER: &str = "AWS Lambda";

/// The lifecycle member a recipe sets environment variables in, and the two variables a
/// generated Lambda component carries: the handler the function names and the runtime it
/// runs on, which is what the Greengrass Lambda support reads to start it.
const RECIPE_SETENV_KEY: &str = "setenv";
const HANDLER_VARIABLE: &str = "AWS_GREENGRASS_LAMBDA_FUNCTION_HANDLER";
const RUNTIME_VARIABLE: &str = "AWS_GREENGRASS_LAMBDA_RUNTIME";

/// The digest algorithm an artifact entry of a generated recipe names: the one the owning
/// service computes over a deployment package (`CodeSha256`).
const ARTIFACT_ALGORITHM: &str = "SHA-256";

/// The recipe members a generated recipe declares, in the order the recipe reference
/// publishes them.
const RECIPE_FORMAT_VERSION_KEY: &str = "RecipeFormatVersion";
const RECIPE_NAME_KEY: &str = "ComponentName";
const RECIPE_DESCRIPTION_KEY: &str = "ComponentDescription";
const RECIPE_PUBLISHER_KEY: &str = "ComponentPublisher";
const RECIPE_SOURCE_KEY: &str = "ComponentSource";
const RECIPE_DEPENDENCIES_KEY: &str = "ComponentDependencies";
const RECIPE_PLATFORM_KEY: &str = "Platform";
const RECIPE_ARTIFACT_ALGORITHM_KEY: &str = "Algorithm";
const RECIPE_ARTIFACT_DIGEST_KEY: &str = "Digest";
const RECIPE_DEPENDENCY_VERSION_KEY: &str = "VersionRequirement";
const RECIPE_DEPENDENCY_TYPE_KEY: &str = "DependencyType";

/// The platform member that names a platform rather than describing it, which is the one key
/// of a `Platform` mapping that is not an attribute ([`super::recipe_platforms`]).
const PLATFORM_NAME_KEY: &str = "name";

/// The platform attribute every core device declares, and the one value of it a Lambda
/// function component supports: "IoT Greengrass currently supports Lambda functions on only
/// Linux core devices" (`CreateComponentVersion`'s own documentation), so a request that
/// names no platform gets that one.
const PLATFORM_OS_KEY: &str = "os";
const PLATFORM_OS_LINUX: &str = "linux";

/// One published Lambda function version, as the service that owns it reports it.
///
/// Every member is that service's answer, not a value computed here: what a generated
/// component reports about the function it was generated from is what a client reads back
/// from Lambda itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedLambdaVersion {
    /// The function's name, which is the component's name when the request states none.
    pub function_name: String,
    /// The published version number, from which the component's version is derived.
    pub version: String,
    /// The function that service calls to begin running the package, when the function
    /// declares one (a function deployed as a container image declares none).
    pub handler: Option<String>,
    /// The runtime identifier the package runs on, under the same condition.
    pub runtime: Option<String>,
    /// The version's own description, when it carries one.
    pub description: Option<String>,
    /// The digest that service computed over this version's deployment package, when it
    /// holds the package's bytes at all.
    pub code_sha256: Option<String>,
}

impl ImportedLambdaVersion {
    /// The version a component gets from this function version when the request states none:
    /// "the version of the Lambda function as a semantic version. For example, if your
    /// function version is 3, the component version becomes 3.0.0"
    /// (`LambdaFunctionRecipeSource$componentVersion`).
    #[must_use]
    pub fn derived_component_version(&self) -> String {
        format!("{}.0.0", self.version)
    }
}

/// Why a `lambdaFunction` import resolved no Lambda function version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LambdaImportFailure {
    /// The ARN names no published version of a Lambda function this endpoint resolves — a
    /// bad request, as the module header states.
    NoSuchVersion,
    /// The owning service could not be asked, or its answer could not be read: a fact about
    /// this process rather than about the request.
    Unreachable,
}

/// The sentence IoT Greengrass refuses a `lambdaArn` that names no Lambda function version
/// with: its fixed text around the value the request carried, which is the only part of it
/// that varies.
#[must_use]
pub fn no_such_lambda_function_message(lambda_arn: &str) -> String {
    format!(
        "Invalid Input: Validation Error: \
         {{{lambda_arn}=No corresponding Lambda function found for specified ARN}}"
    )
}

/// The published Lambda function version `lambda_arn` names, read in the service that owns
/// it.
///
/// `region` is the Region the request was signed for, which is the endpoint the question is
/// put to: a function is a regional resource, so an ARN of another Region names no function
/// there and that service answers so.
pub async fn imported_lambda_version(
    ctx: &OperationContext<'_>,
    region: &str,
    lambda_arn: &str,
) -> Result<ImportedLambdaVersion, LambdaImportFailure> {
    // A value that is not an ARN of one published function version names nothing to import,
    // so no question is put for it at all.
    if importable_function_version(lambda_arn).is_none() {
        return Err(LambdaImportFailure::NoSuchVersion);
    }
    let answered = get_function_configuration(ctx, region, lambda_arn).await?;
    reported_version(&answered).ok_or(LambdaImportFailure::Unreachable)
}

/// The function name and published version number an importable `lambdaArn` carries, or
/// `None` when the value names no such version.
///
/// Three things have to hold. The value is a well-formed resource ARN of that service, read
/// through the crate's one ARN parse (`service_common::arn`), whose resource names a
/// function. Its qualifier is a VERSION NUMBER, because the ARN "must include the version of
/// the function to import" and "you can't use version aliases like `$LATEST`" — and because
/// the component version derived from it is that number plus `.0.0`. And every field of it
/// is within the character set the ARN's own grammar admits, which is what lets the value
/// travel as ONE path segment of the reader's URI: each of those characters stands for
/// itself there.
fn importable_function_version(lambda_arn: &str) -> Option<(&str, &str)> {
    let arn = ::service_common::arn::parse_of(lambda_arn, LAMBDA)?;
    ::service_common::arn::region_label(arn.region)?;
    if !is_partition(arn.partition) || !super::arn_account_field(arn.account) {
        return None;
    }
    let (name, version) = arn
        .resource
        .strip_prefix(FUNCTION_RESOURCE_PREFIX)?
        .split_once(':')?;
    (is_function_name(name) && is_version_number(version)).then_some((name, version))
}

/// Whether `value` is within the character set an ARN's partition field is written with
/// (`aws`, `aws-cn`, `aws-us-gov`, as every model's ARN pattern spells it).
fn is_partition(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Whether `value` is within the character set Lambda's own `FunctionName` admits for a bare
/// function name (that member's pattern spells it `[a-zA-Z0-9-_]`, and the namespaced form
/// also admits `.`).
fn is_function_name(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'.'
        })
}

/// Whether `value` is a published version NUMBER, which is what that service's own `Version`
/// admits beside the unpublished `$LATEST` (`^(\$LATEST|[0-9]+)$`).
fn is_version_number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// The function version an answered configuration document reports.
///
/// `None` when the answer carries neither the function's name nor a published version
/// number, which is an answer this import could not read rather than a function that is not
/// there.
fn reported_version(answered: &::serde_json::Value) -> Option<ImportedLambdaVersion> {
    let text = |member: &str| {
        answered
            .get(member)
            .and_then(::serde_json::Value::as_str)
            .map(str::to_string)
    };
    let function_name = text(FUNCTION_NAME_MEMBER)?;
    let version = text(VERSION_MEMBER).filter(|version| is_version_number(version))?;
    Some(ImportedLambdaVersion {
        function_name,
        version,
        handler: text(HANDLER_MEMBER),
        runtime: text(RUNTIME_MEMBER),
        description: text(DESCRIPTION_MEMBER),
        code_sha256: text(CODE_SHA256_MEMBER),
    })
}

/// Call the Lambda reader for one function version in-process and read the document it
/// answers.
///
/// The request is the one that model binds, put through this crate's one in-process caller
/// ([`super::in_process_calls::signed_get`]); the only value of the request that reaches it
/// is the ARN, held to its own grammar by [`importable_function_version`] before it can land
/// in a path.
async fn get_function_configuration(
    ctx: &OperationContext<'_>,
    region: &str,
    lambda_arn: &str,
) -> Result<::serde_json::Value, LambdaImportFailure> {
    let path = format!("{FUNCTIONS_SPACE}/{lambda_arn}{CONFIGURATION_SUFFIX}");
    let Some(answer) = super::in_process_calls::signed_get(ctx, LAMBDA, region, &path).await
    else {
        return Err(LambdaImportFailure::Unreachable);
    };
    let status = answer.status().as_u16();
    let body = answer.body().bytes().unwrap_or_default();
    if answer.status().is_success() {
        return ::serde_json::from_slice(body).map_err(|_| LambdaImportFailure::Unreachable);
    }
    // The front door's own refusal of the call — an assembly with no Lambda mounted — is a
    // statement about the services mounted here rather than about the function, so it
    // resolves nothing instead of refusing the request.
    if ::service_common::in_process_refusal::is_transport_refusal(body) {
        return Err(LambdaImportFailure::Unreachable);
    }
    if status == NOT_FOUND_STATUS {
        return Err(LambdaImportFailure::NoSuchVersion);
    }
    Err(LambdaImportFailure::Unreachable)
}

/// The component version this service publishes for an imported Lambda function version: the
/// recipe it DERIVES, and the metadata every reader of that version reports.
///
/// What the derived recipe says, and where each part of it comes from:
///
/// * `ComponentName` and `ComponentVersion` — the request's, else the function's own name and
///   its version as a semantic version ([`ImportedLambdaVersion::derived_component_version`]);
/// * `ComponentType` — [`COMPONENT_TYPE_LAMBDA`], which the service assigns rather than the
///   caller;
/// * `ComponentDescription` — the imported version's own description, when it carries one;
/// * `ComponentPublisher` — [`LAMBDA_PUBLISHER`];
/// * `ComponentSource` — the ARN the request asked to import, which is what says WHICH
///   function version this component was generated from;
/// * `ComponentDependencies` — the components the request declared this one depends on;
/// * `Manifests` — one per platform the request declared, else the single Linux platform that
///   is the only one a Lambda function component supports; each carries the deployment
///   package as its one artifact, identified by the digest the owning service computed over
///   it ([`ARTIFACT_ALGORITHM`]);
/// * `Lifecycle` — the environment the function runs under: its handler and its runtime.
///
/// The document is rendered and then held to the same bounds an inline recipe is
/// ([`super::load_document`]), because every later read of this version re-renders it through
/// that same guard; a request whose platforms or dependencies breach one is refused rather
/// than stored as a document no reader could render.
pub fn derived_component_recipe(
    imported: &ImportedLambdaVersion,
    source: &LambdaFunctionRecipeSource,
) -> Result<ParsedRecipe, RecipeError> {
    use ::yaml_rust2::Yaml;

    let component_name = source
        .component_name
        .clone()
        .unwrap_or_else(|| imported.function_name.clone());
    let component_version = source
        .component_version
        .clone()
        .unwrap_or_else(|| imported.derived_component_version());

    let mut document = ::yaml_rust2::yaml::Hash::new();
    document.insert(key(RECIPE_FORMAT_VERSION_KEY), text(RECIPE_FORMAT_VERSION));
    document.insert(key(RECIPE_NAME_KEY), text(&component_name));
    document.insert(key(super::RECIPE_VERSION_KEY), text(&component_version));
    document.insert(key(super::RECIPE_TYPE_KEY), text(COMPONENT_TYPE_LAMBDA));
    if let Some(description) = imported.description.as_deref() {
        document.insert(key(RECIPE_DESCRIPTION_KEY), text(description));
    }
    document.insert(key(RECIPE_PUBLISHER_KEY), text(LAMBDA_PUBLISHER));
    document.insert(key(RECIPE_SOURCE_KEY), text(&source.lambda_arn));
    if let Some(dependencies) = declared_dependencies(source) {
        document.insert(key(RECIPE_DEPENDENCIES_KEY), Yaml::Hash(dependencies));
    }
    document.insert(
        key(super::RECIPE_MANIFESTS_KEY),
        Yaml::Array(platform_manifests(imported, source)),
    );
    document.insert(key(super::RECIPE_LIFECYCLE_KEY), Yaml::Hash(lifecycle(imported)));

    // A generated recipe is a JSON document: that is the format this service renders what it
    // derived in, and `GetComponent` converts it for a caller asking for the other one.
    let format = RecipeFormat::Json;
    let rendered = super::render_document(&Yaml::Hash(document.clone()), format)
        .ok_or(RecipeError::InvalidFormat(RecipePosition::START))?;
    let text = ::std::str::from_utf8(&rendered)
        .map_err(|error| RecipeError::InvalidFormat(RecipePosition::of_byte(&rendered, error.valid_up_to())))?;
    super::load_document(text)?;

    Ok(ParsedRecipe {
        component_name,
        component_version,
        description: imported.description.clone(),
        publisher: Some(LAMBDA_PUBLISHER.to_string()),
        platforms: super::recipe_platforms(&document),
        format,
        stored_recipe: rendered,
    })
}

/// The dependency mapping a generated recipe declares, or `None` when the request declared
/// none: the components the request named, each with the version requirement and the
/// dependency type it stated for that component.
fn declared_dependencies(
    source: &LambdaFunctionRecipeSource,
) -> Option<::yaml_rust2::yaml::Hash> {
    use ::yaml_rust2::Yaml;

    let declared = source.component_dependencies.as_ref()?;
    if declared.is_empty() {
        return None;
    }
    // The request's map is unordered, so the document declares its members by name: a
    // component's recipe does not change between two creates that named the same set.
    let ordered: ::std::collections::BTreeMap<&String, _> = declared.iter().collect();
    let mut dependencies = ::yaml_rust2::yaml::Hash::new();
    for (name, requirement) in ordered {
        let mut declared = ::yaml_rust2::yaml::Hash::new();
        if let Some(version_requirement) = requirement.version_requirement.as_deref() {
            declared.insert(
                key(RECIPE_DEPENDENCY_VERSION_KEY),
                text(version_requirement),
            );
        }
        if let Some(dependency_type) = requirement.dependency_type.as_deref() {
            declared.insert(key(RECIPE_DEPENDENCY_TYPE_KEY), text(dependency_type));
        }
        dependencies.insert(key(name), Yaml::Hash(declared));
    }
    Some(dependencies)
}

/// One manifest per platform the component version supports, each declaring the imported
/// deployment package as its artifact.
fn platform_manifests(
    imported: &ImportedLambdaVersion,
    source: &LambdaFunctionRecipeSource,
) -> Vec<::yaml_rust2::Yaml> {
    use ::yaml_rust2::Yaml;

    let declared = source
        .component_platforms
        .as_deref()
        .filter(|platforms| !platforms.is_empty());
    let platforms: Vec<::yaml_rust2::yaml::Hash> = match declared {
        Some(platforms) => platforms.iter().map(platform_mapping).collect(),
        None => vec![default_platform()],
    };
    platforms
        .into_iter()
        .map(|platform| {
            let mut manifest = ::yaml_rust2::yaml::Hash::new();
            manifest.insert(key(RECIPE_PLATFORM_KEY), Yaml::Hash(platform));
            manifest.insert(
                key(super::RECIPE_LIFECYCLE_KEY),
                Yaml::Hash(::yaml_rust2::yaml::Hash::new()),
            );
            manifest.insert(
                key(super::RECIPE_ARTIFACTS_KEY),
                Yaml::Array(package_artifacts(imported)),
            );
            Yaml::Hash(manifest)
        })
        .collect()
}

/// The `Platform` mapping one declared platform is written as: its friendly name, when it
/// states one, and then its attributes by name.
fn platform_mapping(platform: &ComponentPlatform) -> ::yaml_rust2::yaml::Hash {
    let mut mapping = ::yaml_rust2::yaml::Hash::new();
    if let Some(name) = platform.name.as_deref() {
        mapping.insert(key(PLATFORM_NAME_KEY), text(name));
    }
    let attributes = platform.attributes.iter().flatten();
    let ordered: ::std::collections::BTreeMap<&String, &String> = attributes.collect();
    for (attribute, value) in ordered {
        mapping.insert(key(attribute), text(value));
    }
    mapping
}

/// The one platform a request that declares none supports, as
/// [`PLATFORM_OS_LINUX`] states.
fn default_platform() -> ::yaml_rust2::yaml::Hash {
    let mut platform = ::yaml_rust2::yaml::Hash::new();
    platform.insert(key(PLATFORM_OS_KEY), text(PLATFORM_OS_LINUX));
    platform
}

/// The artifacts one manifest of a generated recipe declares: the imported version's
/// deployment package, identified by the digest the owning service computed over it.
///
/// A version that service holds no package bytes for has no digest to report, and so
/// declares no artifact: there is nothing for a core device to fetch, and a manifest claiming
/// otherwise would name an artifact nothing backs.
fn package_artifacts(imported: &ImportedLambdaVersion) -> Vec<::yaml_rust2::Yaml> {
    let Some(digest) = imported.code_sha256.as_deref() else {
        return Vec::new();
    };
    let mut artifact = ::yaml_rust2::yaml::Hash::new();
    artifact.insert(key(RECIPE_ARTIFACT_ALGORITHM_KEY), text(ARTIFACT_ALGORITHM));
    artifact.insert(key(RECIPE_ARTIFACT_DIGEST_KEY), text(digest));
    vec![::yaml_rust2::Yaml::Hash(artifact)]
}

/// The recipe's own lifecycle: the environment the imported function runs under, which is the
/// handler it names and the runtime it runs on, each written only where the function reports
/// one.
fn lifecycle(imported: &ImportedLambdaVersion) -> ::yaml_rust2::yaml::Hash {
    let mut setenv = ::yaml_rust2::yaml::Hash::new();
    if let Some(handler) = imported.handler.as_deref() {
        setenv.insert(key(HANDLER_VARIABLE), text(handler));
    }
    if let Some(runtime) = imported.runtime.as_deref() {
        setenv.insert(key(RUNTIME_VARIABLE), text(runtime));
    }
    let mut lifecycle = ::yaml_rust2::yaml::Hash::new();
    if !setenv.is_empty() {
        lifecycle.insert(key(RECIPE_SETENV_KEY), ::yaml_rust2::Yaml::Hash(setenv));
    }
    lifecycle
}

/// A recipe mapping's key.
fn key(name: &str) -> ::yaml_rust2::Yaml {
    ::yaml_rust2::Yaml::String(name.to_string())
}

/// A recipe scalar holding text.
fn text(value: &str) -> ::yaml_rust2::Yaml {
    ::yaml_rust2::Yaml::String(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::ComponentDependencyRequirement;

    /// The recipe a derived component version stores, as the JSON document a reader gets.
    fn derived(
        imported: &ImportedLambdaVersion,
        source: &LambdaFunctionRecipeSource,
    ) -> ::serde_json::Value {
        let recipe = derived_component_recipe(imported, source)
            .expect("the derived recipe is within this service's bounds");
        ::serde_json::from_slice(&recipe.stored_recipe)
            .expect("the derived recipe is rendered as JSON")
    }

    /// One published version, as the owning service reports it.
    fn published(version: &str) -> ImportedLambdaVersion {
        ImportedLambdaVersion {
            function_name: "order-intake".to_string(),
            version: version.to_string(),
            handler: Some("app.handler".to_string()),
            runtime: Some("python3.11".to_string()),
            description: Some("the second published version".to_string()),
            code_sha256: Some("Mk9vS0ZQQkNoZWNrc3VtRm9yVGhlUGFja2FnZQ==".to_string()),
        }
    }

    /// A request naming only the ARN to import.
    fn importing(lambda_arn: &str) -> LambdaFunctionRecipeSource {
        LambdaFunctionRecipeSource {
            lambda_arn: lambda_arn.to_string(),
            ..LambdaFunctionRecipeSource::default()
        }
    }

    /// RULE: only an ARN of one PUBLISHED Lambda function version names a function version to
    /// import, and the two halves it resolves to are the function's name and that version.
    ///
    /// The rows differ along what the rule generalises over: the partition, the Region, the
    /// punctuation a function name carries, the width of a version number, and each way a
    /// value fails to name a published version — no qualifier, the unpublished version, an
    /// alias, another resource of that service, another vendor's ARN, a Region field that is
    /// not a label, and values that are not ARNs at all.
    #[test]
    fn only_a_published_function_version_is_importable() {
        /// (case, the value, the halves it names)
        type Row<'a> = (&'a str, &'a str, Option<(&'a str, &'a str)>);
        let rows: &[Row<'_>] = &[
            (
                "a published version",
                "arn:aws:lambda:us-east-1:000000000000:function:order-intake:2",
                Some(("order-intake", "2")),
            ),
            (
                "another partition and Region",
                "arn:aws-us-gov:lambda:us-gov-west-1:000000000000:function:fn_1:1",
                Some(("fn_1", "1")),
            ),
            (
                "a name carrying a dot",
                "arn:aws:lambda:eu-west-2:000000000000:function:com.example.fn:17",
                Some(("com.example.fn", "17")),
            ),
            (
                "a version past one digit",
                "arn:aws:lambda:ap-south-1:000000000000:function:fn:1024",
                Some(("fn", "1024")),
            ),
            (
                "no qualifier at all",
                "arn:aws:lambda:us-east-1:000000000000:function:order-intake",
                None,
            ),
            (
                "the unpublished version",
                "arn:aws:lambda:us-east-1:000000000000:function:order-intake:$LATEST",
                None,
            ),
            (
                "an alias",
                "arn:aws:lambda:us-east-1:000000000000:function:order-intake:live",
                None,
            ),
            (
                "another resource of that service",
                "arn:aws:lambda:us-east-1:000000000000:layer:shared:2",
                None,
            ),
            (
                "another vendor's ARN",
                "arn:aws:greengrass:us-east-1:000000000000:function:order-intake:2",
                None,
            ),
            (
                "a Region field that is not a label",
                "arn:aws:lambda:us-east-1/evil.example.com:000000000000:function:fn:2",
                None,
            ),
            (
                "an account field that is not an account",
                "arn:aws:lambda:us-east-1:tenant/one:function:fn:2",
                None,
            ),
            (
                "a name outside the character set",
                "arn:aws:lambda:us-east-1:000000000000:function:order intake:2",
                None,
            ),
            ("a bare function name", "order-intake", None),
            ("nothing at all", "", None),
        ];
        for (case, value, expected) in rows {
            let resolved = importable_function_version(value);
            assert_eq!(
                resolved, *expected,
                "case {case:?}: expected {expected:?} for {value:?}, got {resolved:?}"
            );
        }
    }

    /// RULE: the component version a request that states none gets is the function's version
    /// as a semantic version — that number, then `.0.0`.
    #[test]
    fn the_component_version_is_the_function_version_as_a_semantic_version() {
        /// (case, the function version, the component version it derives)
        type Row<'a> = (&'a str, &'a str, &'a str);
        let rows: &[Row<'_>] = &[
            ("the first published version", "1", "1.0.0"),
            ("the example the model states", "3", "3.0.0"),
            ("a version past one digit", "42", "42.0.0"),
        ];
        for (case, version, expected) in rows {
            let derived = published(version).derived_component_version();
            assert_eq!(
                derived, *expected,
                "case {case:?}: expected {expected:?}, got {derived:?}"
            );
        }
    }

    /// RULE: the recipe a derived component version stores reports the function it was
    /// generated from — its name and version, the type this service assigns, the ARN that was
    /// imported, the version's description, the handler and runtime it runs under, and the
    /// digest of its deployment package.
    #[test]
    fn the_derived_recipe_reports_the_imported_function() {
        let arn = "arn:aws:lambda:us-east-1:000000000000:function:order-intake:2";
        let imported = published("2");
        let recipe = derived(&imported, &importing(arn));
        /// (case, the JSON pointer into the recipe, the value it must carry)
        type Row<'a> = (&'a str, &'a str, String);
        let rows: Vec<Row<'_>> = vec![
            (
                "the component name defaults to the function's",
                "/ComponentName",
                imported.function_name.clone(),
            ),
            (
                "the component version defaults to the function version as a semver",
                "/ComponentVersion",
                "2.0.0".to_string(),
            ),
            (
                "the type is the one this service assigns a generated component",
                "/ComponentType",
                COMPONENT_TYPE_LAMBDA.to_string(),
            ),
            (
                "the source is the ARN that was imported",
                "/ComponentSource",
                arn.to_string(),
            ),
            (
                "the description is the imported version's own",
                "/ComponentDescription",
                imported.description.clone().unwrap_or_default(),
            ),
            (
                "the publisher is the service the component was generated from",
                "/ComponentPublisher",
                LAMBDA_PUBLISHER.to_string(),
            ),
            (
                "the handler the function names is in the recipe's environment",
                "/Lifecycle/setenv/AWS_GREENGRASS_LAMBDA_FUNCTION_HANDLER",
                imported.handler.clone().unwrap_or_default(),
            ),
            (
                "the runtime it runs on is too",
                "/Lifecycle/setenv/AWS_GREENGRASS_LAMBDA_RUNTIME",
                imported.runtime.clone().unwrap_or_default(),
            ),
            (
                "the one manifest declares the only platform such a component supports",
                "/Manifests/0/Platform/os",
                PLATFORM_OS_LINUX.to_string(),
            ),
            (
                "its artifact names the algorithm the digest was computed with",
                "/Manifests/0/Artifacts/0/Algorithm",
                ARTIFACT_ALGORITHM.to_string(),
            ),
            (
                "and the digest the owning service computed over the package",
                "/Manifests/0/Artifacts/0/Digest",
                imported.code_sha256.clone().unwrap_or_default(),
            ),
        ];
        for (case, pointer, expected) in rows {
            let found = recipe
                .pointer(pointer)
                .and_then(::serde_json::Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                found, expected,
                "case {case:?}: expected {pointer} to be {expected:?}, got {found:?} in {recipe}"
            );
        }
    }

    /// RULE: the request's own `componentName`, `componentVersion`, `componentPlatforms` and
    /// `componentDependencies` override what the function would otherwise supply, and the
    /// metadata the version reports agrees with the recipe it stores.
    #[test]
    fn the_request_overrides_what_the_function_supplies() {
        let arn = "arn:aws:lambda:us-east-1:000000000000:function:order-intake:4";
        let imported = published("4");
        let source = LambdaFunctionRecipeSource {
            lambda_arn: arn.to_string(),
            component_name: Some("com.example.OrderIntake".to_string()),
            component_version: Some("7.2.1".to_string()),
            component_platforms: Some(vec![
                ComponentPlatform {
                    name: Some("Linux x86".to_string()),
                    attributes: Some(
                        [
                            ("os".to_string(), "linux".to_string()),
                            ("architecture".to_string(), "amd64".to_string()),
                        ]
                        .into_iter()
                        .collect(),
                    ),
                },
                ComponentPlatform {
                    name: None,
                    attributes: Some(
                        [("os".to_string(), "linux".to_string())]
                            .into_iter()
                            .collect(),
                    ),
                },
            ]),
            component_dependencies: Some(
                [(
                    "aws.greengrass.Nucleus".to_string(),
                    ComponentDependencyRequirement {
                        version_requirement: Some(">=2.0.0 <3.0.0".to_string()),
                        dependency_type: Some("HARD".to_string()),
                    },
                )]
                .into_iter()
                .collect(),
            ),
            component_lambda_parameters: None,
        };
        let parsed = derived_component_recipe(&imported, &source)
            .expect("the derived recipe is within this service's bounds");
        assert_eq!(
            (parsed.component_name.as_str(), parsed.component_version.as_str()),
            ("com.example.OrderIntake", "7.2.1"),
            "case \"the request states both\": expected the stated name and version, got {:?}",
            (&parsed.component_name, &parsed.component_version)
        );
        assert_eq!(
            parsed.platforms.len(),
            2,
            "case \"two declared platforms\": expected one reported platform per declared one, \
             got {:?}",
            parsed.platforms
        );
        let recipe = derived(&imported, &source);
        /// (case, the pointer, the value)
        type Row<'a> = (&'a str, &'a str, &'a str);
        let rows: &[Row<'_>] = &[
            ("the stated name", "/ComponentName", "com.example.OrderIntake"),
            ("the stated version", "/ComponentVersion", "7.2.1"),
            (
                "the first platform's friendly name",
                "/Manifests/0/Platform/name",
                "Linux x86",
            ),
            (
                "its architecture attribute",
                "/Manifests/0/Platform/architecture",
                "amd64",
            ),
            (
                "the second platform, which states no name",
                "/Manifests/1/Platform/os",
                "linux",
            ),
            (
                "the declared dependency's version requirement",
                "/ComponentDependencies/aws.greengrass.Nucleus/VersionRequirement",
                ">=2.0.0 <3.0.0",
            ),
            (
                "and its dependency type",
                "/ComponentDependencies/aws.greengrass.Nucleus/DependencyType",
                "HARD",
            ),
        ];
        for (case, pointer, expected) in rows {
            let found = recipe
                .pointer(pointer)
                .and_then(::serde_json::Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                found, *expected,
                "case {case:?}: expected {pointer} to be {expected:?}, got {found:?} in {recipe}"
            );
        }
    }

    /// RULE: a member the imported version does not report is not written into the recipe —
    /// a function the owning service holds no package bytes for declares no artifact, and one
    /// that names no handler or runtime carries no environment for them.
    #[test]
    fn a_member_the_function_does_not_report_is_not_written() {
        let arn = "arn:aws:lambda:us-east-1:000000000000:function:imaged:3";
        let imported = ImportedLambdaVersion {
            function_name: "imaged".to_string(),
            version: "3".to_string(),
            handler: None,
            runtime: None,
            description: None,
            code_sha256: None,
        };
        let recipe = derived(&imported, &importing(arn));
        /// (case, the pointer that must carry nothing)
        type Row<'a> = (&'a str, &'a str);
        let rows: &[Row<'_>] = &[
            ("no description", "/ComponentDescription"),
            ("no handler", "/Lifecycle/setenv"),
            ("no artifact entry", "/Manifests/0/Artifacts/0"),
        ];
        for (case, pointer) in rows {
            let found = recipe.pointer(pointer);
            assert_eq!(
                found, None,
                "case {case:?}: expected {pointer} to be absent, got {found:?} in {recipe}"
            );
        }
        let artifacts = recipe.pointer("/Manifests/0/Artifacts");
        assert_eq!(
            artifacts,
            Some(&::serde_json::json!([])),
            "case \"no package bytes\": expected the manifest to declare an empty artifact \
             list, got {artifacts:?} in {recipe}"
        );
    }

    /// RULE: the refusal of a `lambdaArn` that names no Lambda function version states the
    /// value the request carried and nothing else of it.
    #[test]
    fn the_refusal_names_the_arn_the_request_carried() {
        /// (case, the value the request carried)
        type Row<'a> = (&'a str, &'a str);
        let rows: &[Row<'_>] = &[
            (
                "a version nobody published",
                "arn:aws:lambda:us-east-1:000000000000:function:order-intake:2",
            ),
            (
                "an unqualified ARN",
                "arn:aws:lambda:eu-west-1:000000000000:function:order-intake",
            ),
            ("a value that is not an ARN", "order-intake"),
        ];
        for (case, lambda_arn) in rows {
            let message = no_such_lambda_function_message(lambda_arn);
            let expected = format!(
                "Invalid Input: Validation Error: \
                 {{{lambda_arn}=No corresponding Lambda function found for specified ARN}}"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }

    /// RULE: a function version is the one the OWNING service answered with; an answer that
    /// reports no name or no published version number is one this import could not read.
    #[test]
    fn the_version_is_read_from_the_owning_services_answer() {
        /// (case, the answered document, the version it reports)
        type Row<'a> = (&'a str, ::serde_json::Value, Option<&'a str>);
        let rows: Vec<Row<'_>> = vec![
            (
                "a published version",
                ::serde_json::json!({
                    "FunctionName": "order-intake",
                    "Version": "2",
                    "Handler": "app.handler",
                    "Runtime": "python3.11",
                    "CodeSha256": "digest",
                }),
                Some("2"),
            ),
            (
                "the unpublished version",
                ::serde_json::json!({"FunctionName": "order-intake", "Version": "$LATEST"}),
                None,
            ),
            (
                "an answer naming no version",
                ::serde_json::json!({"FunctionName": "order-intake"}),
                None,
            ),
            (
                "an answer naming no function",
                ::serde_json::json!({"Version": "2"}),
                None,
            ),
            ("no document at all", ::serde_json::Value::Null, None),
        ];
        for (case, answered, expected) in rows {
            let read = reported_version(&answered);
            let version = read.as_ref().map(|read| read.version.as_str());
            assert_eq!(
                version, expected,
                "case {case:?}: expected {expected:?}, got {version:?}"
            );
        }
    }
}
