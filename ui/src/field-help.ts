const explanations: Record<string, string> = {
  'Timeout seconds':
    'Request timeout in seconds. Must be positive and no greater than the installation policy’s timeout limit.',
  Namespace:
    'Kubernetes namespace containing your Prokrust resources. Your token must have permission to access it.',
  'Kubernetes bearer token':
    'Paste a Kubernetes bearer token without the Bearer prefix. It stays in this browser session and is cleared when you disconnect.',
  Name: 'Unique resource name in this namespace: 1–63 lowercase letters, numbers or hyphens, starting and ending with a letter or number.',
  'Catalog endpoint':
    'HTTPS endpoint of an Iceberg or Paimon REST catalog, without credentials, a query string or a URL fragment.',
  'Allowed namespaces (one per line; slash-separated components)':
    'Restrict catalog browsing to these namespaces. Use one namespace per line and separate nested components with /.',
  'Bearer token Secret (optional)':
    'Name of an existing Secret in this namespace containing the catalog bearer token. Enter its name, never the token value.',
  'Token Secret key': 'Key inside the selected Secret that contains the bearer token.',
  Bucket:
    'Storage bucket name without a URL scheme. The connector identity must already have access.',
  Prefix:
    'Required bucket-key prefix restricting this connector. Use a relative prefix without a leading slash, repeated slashes or dot segments. Table paths are relative to it.',
  'Data project': 'Google Cloud project containing the BigQuery data to read.',
  'Job project':
    'Google Cloud project used for Storage Read sessions and destination load jobs. The connector identity needs permission for the requested operation.',
  Location:
    'BigQuery region or multi-region containing the permitted datasets, such as US or us-central1.',
  'Allowed datasets (comma-separated)':
    'Dataset IDs this connector may read. Separate IDs with commas; access still depends on its Google identity.',
  'Federation credential ConfigMap (optional)':
    'Name of an existing ConfigMap holding public Google external-account federation configuration. Do not paste private keys or tokens.',
  'Configuration key':
    'Key inside the federation ConfigMap containing the external-account JSON configuration.',
  'Projected token audience':
    'Audience expected by the configured workload identity provider for the projected Kubernetes token.',
  'S3 endpoint': 'HTTP(S) URL for the S3-compatible service, without embedded credentials.',
  Region: 'S3 signing region expected by the endpoint, such as us-east-1.',
  'Existing credential Secret':
    'Name of an existing Secret with AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY keys. Enter its name, never credential values.',
  'Verify TLS certificates':
    'Validate the storage server certificate. Leave enabled for normal use.',
  'Path-style S3 requests':
    'Send the bucket in the URL path rather than as a hostname. Enable when required by your S3-compatible server.',
  'Kubernetes service account (optional)':
    'Policy-approved service account used by source workers. Leave blank to use the approved default.',
  'Namespace (slash-separated)':
    'Catalog namespace containing the table. Use / between nested namespace components.',
  'Table name': 'Existing table name within the selected catalog namespace or warehouse.',
  'Snapshot selection':
    'Current resolves the latest committed snapshot. SnapshotId or Tag selects a specific retained version.',
  Tag: 'Named source snapshot tag. The source must retain the tagged data for ingestion and retries.',
  'Snapshot ID':
    'Exact source snapshot identifier. The source must retain its metadata and data files.',
  'Use an existing strict canonical Parquet dataset':
    'Use only data already matching the strict Prokrust Parquet schema and _READY marker contract. Other files require source inspection and conversion.',
  Feature:
    'Include this column as model input. Identity and event-time columns have separate roles.',
  'Source kind':
    'Map output from a named field, positional field, partition value or composite key. Native tables support named columns and composite keys.',
  'Source column': 'Exact original field name in the source; the output column name may differ.',
  'Source column position (first is 1)':
    'One-based position of a source field. Use for files without usable column names.',
  'Partition name':
    'Name of the hive-style path partition to read, such as country from country=US/.',
  'Composite components':
    'Ordered source columns combined into a stable composite key. Components must have supported types and non-null values.',
  'Empty field':
    'Default preserves empty text for Utf8 and treats empty fields as null for other types. Null explicitly maps empty fields to null; Preserve keeps them for conversion.',
  'Null tokens, one per line':
    'Exact source tokens interpreted as null, one per line. Use only tokens that represent missing values in this dataset.',
  'True tokens, one per line': 'Exact source strings to interpret as Boolean true, one per line.',
  'False tokens, one per line': 'Exact source strings to interpret as Boolean false, one per line.',
  'Date/time format':
    'Explicit parsing pattern for source timestamps, such as %Y-%m-%d. Keep consistent with actual source values.',
  'Local-time timezone':
    'IANA timezone used for timestamps without offsets, such as UTC or America/Los_Angeles.',
  'Epoch unit':
    'Unit of numeric epoch values: seconds, milliseconds, microseconds or nanoseconds since the Unix epoch.',
  'Decimal separator':
    'Single ASCII separator for the fractional part, such as a period or comma. Excludes digits, +, -, e and E; must differ from the grouping separator.',
  'Grouping separator':
    'Single ASCII separator between digit groups. Excludes digits, +, -, e and E; must differ from the decimal separator. Leave blank for no grouping.',
  'Allow approximate floating conversion with rounding':
    'Permit loss of exact numeric precision when converting this column to floating point. Review sampled converted values first.',
  'Binary interpretation':
    'Choose Base64 only when binary source values should be represented as Base64 text.',
  'Identity column name':
    'Output name for the constructed composite key or generated row ID. It must not collide with another output column.',
  'Event-time column':
    'Timestamp column used to decide when each row became available for temporal training.',
  'Default local-time timezone':
    'Default IANA timezone for naive timestamps unless a column supplies its own timezone.',
  'Maximum conversion workers':
    'Upper bound on parallel source conversion workers. Actual concurrency is also limited by policy and available resources.',
  'Partition root (full bucket-key prefix, ending in /)':
    'Full bucket-key prefix before hive-style partition directories. Include the trailing slash; partition mappings are relative to this root.',
  'Decode percent-encoded partition values':
    'Decode URL percent escapes in partition path values before conversion. Enable only if the producer encodes values this way.',
  'Table alias':
    'Unique short name for this table inside the graph. Queries and relationships use this alias.',
  'Relation name':
    'Unique name describing the directed relationship between source and destination tables.',
  'Complete from (optional, UTC)':
    'Earliest event time guaranteed complete by this snapshot. Leave blank when no lower coverage bound is known.',
  'Complete through (UTC)':
    'Latest event time guaranteed complete by this snapshot. Use UTC; this is a data completeness guarantee, not a desired query time.',
  'Graph context': 'Optional graph used to display table relationships and plan compatible joins.',
  'Graph name': 'Unique Kubernetes name for this graph definition in the current namespace.',
  'Tables in this graph':
    'Select existing table definitions to include in this graph. This selection references definitions rather than copying data.',
  'Source Id column': 'Identity column containing references to rows in the destination table.',
  'Destination table / primary key':
    'Destination table and its compatible identity column. Only supported key type combinations are offered.',
  'Relationship name':
    'Unique name for this directed link. Choose a name that explains the relationship.',
  'Unmatched keys':
    'Error rejects missing destination keys during graph materialization. Warning allows materialization to continue when destination rows are missing.',
  'Catalog namespace':
    'Permitted namespace returned by the catalog. Browse additional pages when the desired namespace is not yet listed.',
  'Catalog table':
    'Existing table in the selected namespace. Select it to populate the source definition, then inspect its schema.',
  'Ready marker':
    'Producer-created marker filename, such as _READY, identifying a committed dataset version. Used with Committed dataset selection.',
  'Include patterns, one per line':
    'Glob patterns selecting files relative to the source path. Multiple matching files must represent the same logical table.',
  'Exclude patterns, one per line':
    'Glob patterns removing marker, metadata or unrelated files from the selected source. Exclusions apply after inclusion.',
  Compression:
    'CSV/TSV stream compression. Auto detects gzip headers; choose Gzip or Uncompressed to set it explicitly.',
  Delimiter:
    'ASCII character separating CSV fields. Leave blank for sample-based detection or enter \\t for tab-separated data.',
  'Quote character':
    'One non-newline ASCII character wrapping quoted CSV/TSV fields, usually a double quote. Must differ from the delimiter.',
  'Escape character':
    'Optional non-newline ASCII character escaping quoted CSV/TSV fields. Must differ from the delimiter.',
  'First record is a header':
    'Use the first record as source column names. Disable for files whose first record contains data.',
  'Doubled quotes escape quotes':
    'Interpret two adjacent quote characters inside a quoted field as a literal quote.',
  'Anchor time (UTC, temporal queries only)':
    'UTC prediction time used to enforce temporal feature availability. Required only for temporal queries.',
  'Output partitions':
    'Number of output partitions for batch prediction. More partitions can increase parallelism and the number of result files.',
  'Save results to':
    'Choose managed output storage or an explicitly configured external destination.',
  'Destination prefix':
    'Output path prefix within the destination storage connector. Avoid overlapping unrelated result datasets.',
  Dataset: 'Existing BigQuery dataset allowed by the selected destination connector.',
  Table: 'BigQuery destination table name within the selected dataset.',
  'Write mode':
    'WriteIfEmpty requires an empty destination table; Append adds rows; Overwrite replaces existing table data. Review before creating the run.',
  'Resource requests and limits (JSON)':
    'Kubernetes requests control scheduling. CPU/GPU license reservations use workload limits and controller-managed execution envelopes. Resource settings must meet installation policy.',
  'Query name': 'Unique Kubernetes resource name for the prediction query in this namespace.',
  'Prediction Query Language':
    'Define the target to predict and row identity using PQL. The selected graph supplies table and relationship names.',
  'Study name':
    'Unique Kubernetes name for this study, which evaluates candidate configurations across matched seeds.',
  'Run name': 'Unique Kubernetes name for one training run.',
  'Selection objective':
    'A run uses this metric to select a checkpoint. A study uses it to compare trials. You can set a separate checkpoint metric in model settings.',
  'Matched seeds':
    'Comma-separated integer random seeds. Each candidate uses the same seeds for comparable trial results.',
  Seed: 'Integer random seed controlling this run’s randomized initialization and sampling.',
  'Candidate hidden dimensions':
    'Comma-separated positive hidden dimensions to evaluate as study candidates.',
  'Concurrent trials':
    'Maximum study trials running at the same time. Each trial needs its own compute and licensed capacity.',
  train:
    'Percentage of rows allocated to training. Train, validation and test percentages must total 100.',
  validation:
    'Percentage held out for validation and model selection. All split percentages must total 100.',
  test: 'Percentage held out for test evaluation. Study trials select models using validation metrics without evaluating this split.',
  'Anchor start (UTC)': 'First UTC anchor in the temporal training schedule.',
  'Anchor end (UTC)':
    'Exclusive UTC end of the temporal anchor schedule. Keep the schedule within verified snapshot coverage.',
  'Anchor step':
    'Interval between training anchors, such as 30d. Use a positive duration appropriate to the prediction horizon.',
  'Fanout per layer':
    'This form accepts one to three positive neighbor counts, one per model layer. Larger fanouts increase the sampled graph size.',
  'Temporal sampling':
    'Strategy for choosing eligible historical neighbors before each anchor. Future rows remain excluded.',
  'Hidden dimension':
    'Width of hidden model representations. Larger values increase capacity, memory and training cost.',
  Dropout:
    'Fraction of activations randomly dropped during training to reduce overfitting. Range: 0 to less than 1.',
  'Learning rate':
    'Optimizer step size. Smaller values change weights more slowly; excessively large values may destabilize training.',
  'Batch size':
    'Training examples processed per optimizer step. Larger batches generally require more memory.',
  'Maximum epochs':
    'Maximum complete passes through the training data. Early stopping may finish sooner.',
  'Early stopping patience':
    'Number of consecutive validation checks without sufficient improvement before training stops. By default validation runs once per epoch.',
  'CPU workers':
    'Parallel workers for CPU training: 1 runs serially; 2–64 use parallel CPU training. CUDA training requires 1.',
  'Minimum replicas':
    'Minimum replicas for Standard serving. Must be at least one and meet the installation policy’s minimum.',
  'Maximum replicas':
    'Maximum replicas for Standard serving. Must be at least the chosen minimum and no greater than the installation policy’s maximum.',
  'Target concurrency':
    'Maximum simultaneous model-server requests, set by the trusted serving policy.',
}
export function fieldHelp(label: string): string {
  return (
    explanations[label] ||
    `Choose an existing ${label.toLowerCase()} in this namespace. Only resources permitted by your token are available; refresh choices to load current status.`
  )
}
