// SPDX-License-Identifier: CC0-1.0

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    emulator_core_build_support::generate("com_amazonaws_lambda_awsgirapiservice", "smithy-model/com-amazonaws-lambda-awsgirapiservice.json", "src");
    embed_library_sources();
    embed_service_models();
}

/// Where the table of the models `state::execution::aws_api` reads is written, and the name
/// that module includes it under.
const SERVICE_MODELS_FILE: &str = "service_models.rs";

/// Every Smithy model `state::execution::aws_api` reads, as (the constant that module holds
/// it under, the service whose crate ships it).
///
/// A service's id is also the name of its crate's directory and of the model file in it:
/// `services/service-<id>/smithy-model/<id>.json`, which is where each of these is read
/// from — this crate's own model included, read the same way as every other entry's.
const SERVICE_MODELS: &[(&str, &str)] = &[
    ("SQS_MODEL", "com-amazonaws-sqs-amazonsqs"),
    (
        "SNS_MODEL",
        "com-amazonaws-sns-amazonsimplenotificationservice",
    ),
    (
        "STS_MODEL",
        "com-amazonaws-sts-awssecuritytokenservicev20110615",
    ),
    (
        "IAM_MODEL",
        "com-amazonaws-iam-awsidentitymanagementv20100508",
    ),
    ("EVENTBRIDGE_MODEL", "com-amazonaws-eventbridge-awsevents"),
    ("PIPES_MODEL", "com-amazonaws-pipes-pipes"),
    ("DYNAMODB_MODEL", "com-amazonaws-dynamodb-dynamodb-20120810"),
    (
        "CLOUDWATCH_LOGS_MODEL",
        "com-amazonaws-cloudwatchlogs-logs-20140328",
    ),
    (
        "CLOUDWATCH_MODEL",
        "com-amazonaws-cloudwatch-graniteserviceversion20100801",
    ),
    (
        "SECRETSMANAGER_MODEL",
        "com-amazonaws-secretsmanager-secretsmanager",
    ),
    ("SSM_MODEL", "com-amazonaws-ssm-amazonssm"),
    ("KMS_MODEL", "com-amazonaws-kms-trentservice"),
    (
        "APIGATEWAY_MODEL",
        "com-amazonaws-apigateway-backplanecontrolservice",
    ),
    (
        "APIGATEWAYMANAGEMENTAPI_MODEL",
        "com-amazonaws-apigatewaymanagementapi-apigatewaymanagementapi",
    ),
    ("SES_MODEL", "com-amazonaws-ses-simpleemailservice"),
    ("SESV2_MODEL", "com-amazonaws-sesv2-simpleemailservice-v2"),
    ("S3_MODEL", "com-amazonaws-s3-amazons3"),
    ("SFN_MODEL", "com-amazonaws-sfn-awsstepfunctions"),
    ("RDS_DATA_MODEL", "com-amazonaws-rdsdata-rdsdataservice"),
    (
        "OPENSEARCH_MODEL",
        "com-amazonaws-opensearch-amazonopensearchservice",
    ),
    ("XRAY_MODEL", "com-amazonaws-xray-awsxray"),
    (
        "CLOUDFRONT_MODEL",
        "com-amazonaws-cloudfront-cloudfront2020-05-31",
    ),
    ("RDS_MODEL", "com-amazonaws-rds-amazonrdsv19"),
    ("GLUE_MODEL", "com-amazonaws-glue-awsglue"),
    (
        "APPCONFIGDATA_MODEL",
        "com-amazonaws-appconfigdata-appconfigdata",
    ),
    ("APPCONFIG_MODEL", "com-amazonaws-appconfig-amazonappconfig"),
    (
        "CONFIG_MODEL",
        "com-amazonaws-configservice-starlingdoveservice",
    ),
    (
        "CODEDEPLOY_MODEL",
        "com-amazonaws-codedeploy-codedeploy-20141006",
    ),
    (
        "CODEPIPELINE_MODEL",
        "com-amazonaws-codepipeline-codepipeline-20150709",
    ),
    (
        "REKOGNITION_MODEL",
        "com-amazonaws-rekognition-rekognitionservice",
    ),
    (
        "BEDROCK_AGENT_RUNTIME_MODEL",
        "com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice",
    ),
    (
        "BEDROCK_AGENT_MODEL",
        "com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda",
    ),
    (
        "OPENSEARCHSERVERLESS_MODEL",
        "com-amazonaws-opensearchserverless-opensearchserverless",
    ),
    ("KINESIS_MODEL", "com-amazonaws-kinesis-kinesis-20131202"),
    (
        "COGNITO_IDP_MODEL",
        "com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice",
    ),
    ("IOT_MODEL", "com-amazonaws-iot-awsiotservice"),
    (
        "IOT_DATA_MODEL",
        "com-amazonaws-iotdataplane-iotmoonrakerservice",
    ),
    ("S3VECTORS_MODEL", "com-amazonaws-s3vectors-s3vectors"),
    ("TRANSFER_MODEL", "com-amazonaws-transfer-transferservice"),
    ("EC2_MODEL", "com-amazonaws-ec2-amazonec2"),
    (
        "CLOUDFORMATION_MODEL",
        "com-amazonaws-cloudformation-cloudformation",
    ),
    ("SCHEDULER_MODEL", "com-amazonaws-scheduler-awschronosservice"),
    ("BATCH_MODEL", "com-amazonaws-batch-awsbatchv20160810"),
    (
        "ECR_MODEL",
        "com-amazonaws-ecr-amazonec2containerregistry-v20150921",
    ),
    (
        "ECS_MODEL",
        "com-amazonaws-ecs-amazonec2containerservicev20141113",
    ),
    (
        "FSX_MODEL",
        "com-amazonaws-fsx-awssimbaapiservice-v20180301",
    ),
    ("LAMBDA_MODEL", "com-amazonaws-lambda-awsgirapiservice"),
];

/// Put the WIRE FACTS of every model `state::execution::aws_api` reads into this crate, each
/// under the constant that module holds it by.
///
/// A call a running function makes to another service is bound by that service's own Smithy
/// model, so the model that seam reads is the file the other service's emulator is generated
/// from — the same file, so nothing read out of it can drift from the surface that service
/// serves. What goes into the binary is that model's facts: the entries that are prose for a
/// human reader of the API and the ones that are test material for a code generator have no
/// reader here, and a build that embedded them would put tens of megabytes of text no call
/// consults into the emulator.
fn embed_service_models() {
    let dropped = smithy_model_embed::dropped_for_wire_facts();
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let mut rendered = String::from("use super::model_text::ModelText;\n");
    for (constant, service) in SERVICE_MODELS {
        let model = PathBuf::from(format!("../service-{service}/smithy-model/{service}.json"));
        let embedded = smithy_model_embed::embed(&model, &dropped);
        let facts = std::fs::read(&embedded).expect("the facts-only copy must be readable");
        let blob = out_dir.join(format!("{service}.deflate"));
        std::fs::write(&blob, deflated(&facts)).expect("the compressed model must be written");
        writeln!(
            rendered,
            "/// Where `{service}`'s inflated model is kept, for every read after the first.\n\
             static {constant}_TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();\n\
             /// The wire facts of `{service}`'s own Smithy model, held compressed.\n\
             pub(super) const {constant}: ModelText =\n    \
             ModelText::new(include_bytes!({:?}), &{constant}_TEXT, {});",
            blob.display().to_string(),
            facts.len()
        )
        .expect("the table renders into a string");
    }
    std::fs::write(out_dir.join(SERVICE_MODELS_FILE), rendered)
        .expect("the model table must be written");
}

/// Where the generated lookup table of the Python standard library's own sources is written,
/// and the name `state::execution::python_library` includes it under.
const LIBRARY_SOURCES_FILE: &str = "python_library_sources.rs";

/// Where the library's own sources are written, compressed, for that table to hold.
const LIBRARY_SOURCES_BLOB: &str = "python_library_sources.deflate";

/// Put the SOURCE of every module of the Python standard library the interpreter ships into
/// this crate, keyed by that module's path inside the library.
///
/// A `python3.x` execution environment holds its managed runtime's standard library as files
/// under the runtime's own library directory, which is what makes a traceback frame inside one
/// of those modules carry the source line it is standing on. The interpreter embedded here
/// imports that library from a FROZEN copy — compiled code objects, no text — so the source
/// those code objects were compiled from is taken here, at build time, from the same library
/// the frozen copy is built out of: the line a frame names is the line the running code really
/// was compiled from, and nothing is read from a host path while a function runs.
///
/// The ONE directory read is the interpreter's own library, at the path that same dependency
/// states for it: no path here comes from a request, from the environment or from anything a
/// caller can steer, and what the build leaves behind is a table of text in this crate rather
/// than a path for the running emulator to open. That directory IS the frozen set — the
/// dependency freezes the whole of it, module for module — so the table is the library the
/// interpreter imports and nothing besides; a file of it that is not a module (its licence,
/// its readme) is left out by taking only `.py` entries.
///
/// What goes into the binary is that text COMPRESSED, as one DEFLATE stream the whole table
/// indexes into, because it is read only where a traceback frame stands inside the library:
/// an expanded copy would spend megabytes of read-only data per binary this crate is linked
/// into on text no served request consults.
fn embed_library_sources() {
    let root = Path::new(rustpython_pylib::LIB_PATH);
    let mut held: Vec<(String, PathBuf)> = Vec::new();
    collect_modules(root, root, &mut held);
    assert!(
        !held.is_empty(),
        "the interpreter's own library holds no module under {}, so no frame inside it could \
         carry its source line",
        root.display()
    );
    held.sort();
    // The library is read as a whole, so the build reruns when the directory it is read from
    // changes: nothing under it is included by name any more.
    println!("cargo:rerun-if-changed={}", root.display());

    let mut sources = String::new();
    let mut rendered = String::from(
        "/// Every module of the standard library the interpreter ships, as (the module's path\n\
         /// inside the library, where that module's own source starts inside the inflated\n\
         /// text, and how many bytes of it that source is). Sorted by path, which is what\n\
         /// [`library_source`] resolves a frame's module through.\n\
         static LIBRARY_SOURCE_INDEX: &[(&str, usize, usize)] = &[\n",
    );
    for (path, file) in &held {
        let source = std::fs::read_to_string(file).unwrap_or_else(|error| {
            panic!(
                "a module of the interpreter's own library must be readable at {}: {error}",
                file.display()
            )
        });
        writeln!(rendered, "    ({path:?}, {}, {}),", sources.len(), source.len())
            .expect("the table renders into a string");
        sources.push_str(&source);
    }
    rendered.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let blob = out_dir.join(LIBRARY_SOURCES_BLOB);
    std::fs::write(&blob, deflated(sources.as_bytes()))
        .expect("the library's sources must be written");
    let table = format!(
        "/// The sources of every module above, concatenated in the table's order and held\n\
         /// DEFLATE-compressed: this is text a traceback frame inside the library reads, and\n\
         /// a build that held it expanded would put megabytes of it into the read-only data\n\
         /// of every binary this crate is linked into.\n\
         static LIBRARY_SOURCES_DEFLATED: &[u8] = include_bytes!({:?});\n\
         \n\
         /// How many bytes the text above inflates to, so the one inflation allocates once.\n\
         const LIBRARY_SOURCES_LENGTH: usize = {};\n\
         \n\
         {rendered}",
        blob.display().to_string(),
        sources.len()
    );
    std::fs::write(out_dir.join(LIBRARY_SOURCES_FILE), table)
        .expect("the library source table must be written");
}

/// `bytes` as one DEFLATE stream, compressed as small as the implementation goes: this runs
/// once per build of this crate, and what it saves is paid back on every link of it.
fn deflated(bytes: &[u8]) -> Vec<u8> {
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    encoder
        .write_all(bytes)
        .expect("the compressor takes the whole text");
    encoder.finish().expect("the compressed stream completes")
}

/// Every `.py` file under `directory`, each with its path relative to `root` — the path a
/// module of the library is held at, and the one a frame of it is resolved by.
///
/// A directory that cannot be read fails the BUILD rather than leaving the table short: a
/// short table is a frame rendered without its source line, which is the defect this table
/// exists to answer.
fn collect_modules(root: &Path, directory: &Path, held: &mut Vec<(String, PathBuf)>) {
    let entries = std::fs::read_dir(directory).unwrap_or_else(|error| {
        panic!(
            "the interpreter's own library must be readable at {}: {error}",
            directory.display()
        )
    });
    for entry in entries {
        let entry = entry.unwrap_or_else(|error| {
            panic!(
                "the interpreter's own library must be readable at {}: {error}",
                directory.display()
            )
        });
        // The entry's OWN kind, which does not follow a link: a symlinked directory is left
        // alone rather than descended, so the walk cannot be sent round a cycle.
        let is_directory = entry
            .file_type()
            .unwrap_or_else(|error| {
                panic!(
                    "the interpreter's own library must be readable at {}: {error}",
                    directory.display()
                )
            })
            .is_dir();
        let path = entry.path();
        if is_directory {
            collect_modules(root, &path, held);
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "py") {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .expect("a file found under the library root is under it");
        // Held under the path the module is at inside the library, with `/` separators
        // whatever the host writes a path with, because that is the path the runtime names a
        // module's file by.
        let relative = relative
            .components()
            .map(|component| component.as_os_str().display().to_string())
            .collect::<Vec<_>>()
            .join("/");
        held.push((relative, path));
    }
}
