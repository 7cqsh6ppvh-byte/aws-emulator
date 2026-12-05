// SPDX-License-Identifier: CC0-1.0

//! What a submitted Spark application's dataset is COMPOSED OF: the files
//! `pyspark.sql.DataFrame.inputFiles` reports — end to end over the wire, with Amazon S3
//! mounted beside Amazon EMR on one engine (the harness `tests/all/spark_step_application.rs`
//! owns).
//!
//! THE RULE: `DataFrame.inputFiles` "returns a best-effort snapshot of the files that compose
//! this DataFrame", so a dataset read from a path reports the objects that read covered, a
//! dataset computed over it reports the same files, and one the application named by its own
//! values reports none. A Hive-partitioned write lays its partition column in the PATH rather
//! than in the leaf files, so a read of the directory recovers that column while a read of one
//! leaf file does not carry it.
//!
//! The rows span what a dataset was composed from: a partitioned directory of several leaf
//! files, one of those leaf files on its own, a dataset narrowed by a filter, the union of two
//! reads, and a dataset built from the application's own values. Each row is one line of the
//! report the application carries back into Amazon S3, so the whole surface is observed through
//! one step that really ran — beside the two expressions of the same public API that are about
//! the rows themselves: the file one row was read from (`input_file_name()`) and a function of
//! the application applied to each of them (`udf`).

use serde_json::json;

use crate::spark_step_application::{drained, emr_ok, emulator, object, put_object, s3, BUCKET};

/// The roles a launch names, as the harness names them.
const INSTANCE_PROFILE: &str = "EMR_EC2_DefaultRole";
const SERVICE_ROLE: &str = "EMR_DefaultRole";

/// The key the application is written under.
const JOB_KEY: &str = "jobs/input_files.py";

/// Where the partitioned dataset is written and read back.
const DATA_PREFIX: &str = "datasets/partitioned";

/// The key the application carries its report back under.
const REPORT_KEY: &str = "datasets/report.txt";

/// The application the two steps submit: the write leg lays a partitioned dataset down, and the
/// read leg reports what each dataset it builds is composed of.
///
/// Every line it writes is `<case>|<value>`, so the suite reads the surface back as the
/// application observed it.
fn application() -> String {
    format!(
        r#"
import sys
from pyspark.sql import SparkSession
from pyspark.sql import functions as F

spark = SparkSession.builder.getOrCreate()
mode, base = sys.argv[1], sys.argv[2]
rows = [(1, "red"), (2, "blue"), (3, "red"), (4, "blue")]
if mode == "write":
    spark.createDataFrame(rows, "id bigint, colour string").write.partitionBy(
        "colour"
    ).parquet(base)
    spark.stop()
    sys.exit(0)

root = spark.read.parquet(base)
files = sorted(root.inputFiles())
leaf = spark.read.parquet(files[0])
filtered = root.filter(root.id > 1)
joined = spark.read.parquet(files[0]).union(spark.read.parquet(files[1]))
made = spark.createDataFrame(rows, "id bigint, colour string")
named = sorted(
    set(row[0] for row in root.select(F.input_file_name()).collect())
)
doubled = sorted(
    row[0] for row in root.select(F.udf(lambda value: value * 2)(F.col("id"))).collect()
)
report = [
    "directory|%d" % (len(files),),
    "directory-rows|%d" % (root.count(),),
    "directory-columns|%s" % (",".join(sorted(root.columns)),),
    "leaf|%s" % (",".join(leaf.inputFiles()),),
    "leaf-columns|%s" % (",".join(sorted(leaf.columns)),),
    "filtered|%d" % (len(filtered.inputFiles()),),
    "filtered-rows|%d" % (filtered.count(),),
    "union|%d" % (len(joined.inputFiles()),),
    "made|%d" % (len(made.inputFiles()),),
    "partitions|%s" % (",".join(sorted(held.rsplit("/", 2)[1] for held in files)),),
    "named|%s" % ("yes" if named == files else "no",),
    "made-named|%s" % (
        ",".join(set(row[0] for row in made.select(F.input_file_name()).collect())),
    ),
    "doubled|%s" % (",".join(str(value) for value in doubled),),
]
text = "\n".join(report) + "\n"
path = spark._jvm.org.apache.hadoop.fs.Path("s3://{BUCKET}/{REPORT_KEY}")
handle = path.getFileSystem(spark._jsc.hadoopConfiguration()).create(path, True)
handle.write(bytearray(text.encode("utf-8")))
handle.close()
spark.stop()
"#
    )
}

/// The `StepConfig` of one leg: a `spark-submit` of the application in `mode`.
fn step(mode: &str) -> serde_json::Value {
    json!({
        "Name": format!("the {mode} leg"),
        "ActionOnFailure": "CONTINUE",
        "HadoopJarStep": {
            "Jar": "command-runner.jar",
            "Args": [
                "spark-submit",
                "--deploy-mode",
                "client",
                format!("s3://{BUCKET}/{JOB_KEY}"),
                mode,
                format!("s3://{BUCKET}/{DATA_PREFIX}"),
            ],
        },
    })
}

/// The write leg lays the partitioned dataset down and the read leg reports what every dataset
/// it builds is composed of: the directory's own leaf files, one leaf file on its own, a
/// narrowed dataset, a union of two reads, and a dataset nothing was read for.
#[tokio::test]
async fn a_dataset_reports_the_files_it_was_read_from() {
    let router = emulator();
    let (status, answered) = s3(&router, "PUT", &format!("/{BUCKET}"), &[]).await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
    put_object(&router, "the application", JOB_KEY, application().as_bytes()).await;

    let launched = emr_ok(
        &router,
        "RunJobFlow",
        json!({
            "Name": "input files",
            "ReleaseLabel": "emr-6.15.0",
            "JobFlowRole": INSTANCE_PROFILE,
            "ServiceRole": SERVICE_ROLE,
            "Applications": [{ "Name": "Spark" }],
            // One at a time, so the read leg runs over what the write leg left.
            "StepConcurrencyLevel": 1,
            "Steps": [step("write"), step("read")],
            "Instances": {
                "InstanceCount": 1,
                "MasterInstanceType": "m5.xlarge",
                "KeepJobFlowAliveWhenNoSteps": true,
            },
        }),
    )
    .await;
    let cluster_id = launched["JobFlowId"]
        .as_str()
        .expect("RunJobFlow answers a JobFlowId")
        .to_string();

    let steps = drained("the two legs", &router, &cluster_id).await;
    let report = object(&router, REPORT_KEY).await;
    for (ordinal, step) in steps.iter().enumerate() {
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "leg {ordinal}: expected the step its application completed, got {step}"
        );
    }
    let report = report.unwrap_or_else(|| {
        panic!("expected the application's own report back, and the read leg wrote none")
    });
    let held: Vec<(String, String)> = report
        .lines()
        .filter_map(|line| line.split_once('|'))
        .map(|(case, value)| (case.to_string(), value.to_string()))
        .collect();
    // The two leaf files of the partitioned write, as the application sorted them.
    let leaves: Vec<String> = vec![
        format!("s3://{BUCKET}/{DATA_PREFIX}/colour=blue/"),
        format!("s3://{BUCKET}/{DATA_PREFIX}/colour=red/"),
    ];
    // (case, the value the rule gives it)
    let expected: Vec<(&str, String)> = vec![
        // One leaf file per partition of the write, and no committer marker among them.
        ("directory", "2".to_string()),
        ("directory-rows", "4".to_string()),
        ("directory-columns", "colour,id".to_string()),
        // A read of ONE leaf file is composed of that file alone.
        ("leaf", leaves[0].clone()),
        // The partition column lives in the path, so a leaf file does not carry it.
        ("leaf-columns", "id".to_string()),
        // A dataset computed over another is composed of the same files.
        ("filtered", "2".to_string()),
        ("filtered-rows", "3".to_string()),
        ("union", "2".to_string()),
        // Nothing was read for a dataset the application named by its own values.
        ("made", "0".to_string()),
        ("partitions", "colour=blue,colour=red".to_string()),
        // Each ROW carries the file it was read from, which is what a projection of
        // `input_file_name()` answers: the files it names are the ones the dataset is
        // composed of, and a row no read produced carries none.
        ("named", "yes".to_string()),
        ("made-named", String::new()),
        // A function of the application, applied to every row through `udf`.
        ("doubled", "2,4,6,8".to_string()),
    ];
    for (case, value) in expected {
        let answered = held
            .iter()
            .find(|(held, _value)| held == case)
            .map(|(_held, value)| value.clone());
        match case {
            // The one row whose value is a PATH: the leaf the application read is the first of
            // the files the directory is composed of, whose own name no row can spell.
            "leaf" => assert!(
                answered
                    .as_deref()
                    .is_some_and(|held| held.starts_with(&value) && held.ends_with(".parquet")),
                "case {case:?}: expected a leaf file under {value}, got {answered:?}"
            ),
            _ => assert_eq!(
                answered.as_deref(),
                Some(value.as_str()),
                "case {case:?}: expected {value:?}, got {answered:?} in {report:?}"
            ),
        }
    }
}
