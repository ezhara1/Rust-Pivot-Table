 //! rust-pivot: A small Rust CLI that reads a CSV and produces pivot-table style summaries
 //! with simple aggregations (sum, count, avg, min, max). It can optionally pivot across
 //! a column and render quick bar charts to a PNG for simple group-bys.
 //!
 //! High-level flow:
 //! - Parse command line arguments (Cli)
 //! - Open and read CSV, build a header index
 //! - Depending on whether a pivot column is provided:
 //!   - Simple group-by over `rows`
 //!   - Full pivot: `rows` as keys, `columns` as categories, aggregate `values`
 //! - Print results as a Markdown-like table or as CSV
 //! - Optionally, draw a quick bar chart for simple group-by
 use std::collections::{BTreeSet, HashMap};
 use std::fs;
 use std::path::{Path, PathBuf};

 use anyhow::{anyhow, Context, Result};
 use clap::{ArgEnum, Parser};
 use csv::StringRecord;
 use plotters::prelude::*;

/// Aggregation function to apply to the selected `values` column (or row count).
#[derive(Copy, Clone, Debug, Eq, PartialEq, ArgEnum)]
enum AggFn {
    /// Sum numeric values.
    Sum,
    /// Count rows (does not require a `values` column).
    Count,
    /// Average of numeric values.
    Avg,
    /// Minimum observed numeric value.
    Min,
    /// Maximum observed numeric value.
    Max,
}

impl Default for AggFn {
    fn default() -> Self {
        AggFn::Sum
    }
}

/// Output format for the summarized results.
#[derive(Copy, Clone, Debug, Eq, PartialEq, ArgEnum)]
enum OutputFmt {
    /// Render a simple Markdown-like table to stdout.
    Table,
    /// Render CSV to stdout.
    Csv,
}

impl Default for OutputFmt {
    fn default() -> Self {
        OutputFmt::Table
    }
}

/// Chart type for quick visualization (only for simple group-by with 1 row field).
#[derive(Copy, Clone, Debug, Eq, PartialEq, ArgEnum)]
enum ChartType {
    /// Do not render a chart.
    None,
    /// Vertical bar chart saved as PNG.
    Bar,
}

impl Default for ChartType {
    fn default() -> Self {
        ChartType::None
    }
}

/// Sort order for the aggregated results.
#[derive(Copy, Clone, Debug, Eq, PartialEq, ArgEnum)]
enum SortOrder {
    /// Ascending order (smallest first).
    Asc,
    /// Descending order (largest first).
    Desc,
    /// Leave rows in original insertion order.
    None,
}

impl Default for SortOrder {
    fn default() -> Self {
        SortOrder::Desc
    }
}

/// Command line arguments for the `rust-pivot` tool.
#[derive(Parser, Debug)]
#[clap(name = "rust-pivot", version, about = "CSV pivot table & quick charts", author = "")]
struct Cli {
    /// Input CSV file path
    #[clap(short, long)]
    input: PathBuf,

    /// Row key fields (comma-separated)
    #[clap(long, value_delimiter = ',')]
    rows: Vec<String>,

    /// Optional column field to pivot across
    #[clap(long)]
    columns: Option<String>,

    /// Numeric value field (required unless --agg count)
    #[clap(long)]
    values: Option<String>,

    /// Aggregation function
    #[clap(long, default_value_t = AggFn::Sum, arg_enum)]
    agg: AggFn,

    /// Output format for summary (table or csv)
    #[clap(long, default_value_t = OutputFmt::Table, arg_enum)]
    out: OutputFmt,

    /// Quick chart type (only for simple group-by)
    #[clap(long, default_value_t = ChartType::None, arg_enum)]
    chart: ChartType,

    /// Output image path for chart (PNG)
    #[clap(long)]
    chart_output: Option<PathBuf>,

    /// Max rows to display
    #[clap(long)]
    limit: Option<usize>,

    /// CSV delimiter (default ",")
    #[clap(long, default_value = ",")]
    delimiter: String,

    /// Sort rows by aggregated value
    #[clap(long, default_value_t = SortOrder::Desc, arg_enum)]
    sort: SortOrder,

    /// Top N categories to plot in chart
    #[clap(long, default_value_t = 20)]
    chart_top: usize,
}

/// Accumulator for aggregations over numeric values.
#[derive(Clone, Debug, Default)]
struct Agg {
    /// Sum of observed numeric values.
    sum: f64,
    /// Count of rows contributing to this accumulator.
    count: u64,
    /// Minimum observed numeric value.
    min: f64,
    /// Maximum observed numeric value.
    max: f64,
    /// Indicates if at least one value has been seen (min/max are only valid then).
    seen: bool,
}

impl Agg {
    /// Adds one numeric value into the accumulator, updating sum/count/min/max.
    fn add_value(&mut self, v: f64) {
        self.sum += v;
        self.count += 1;
        if !self.seen {
            self.min = v;
            self.max = v;
            self.seen = true;
        } else {
            if v < self.min {
                self.min = v;
            }
            if v > self.max {
                self.max = v;
            }
        }
    }

    /// Increments the row count (used for `count` aggregation when no numeric values are needed).
    fn inc_count(&mut self) {
        self.count += 1;
    }

    /// Returns the aggregated value for the configured function.
    ///
    /// - Sum: running sum
    /// - Count: number of rows
    /// - Avg: sum / count (0.0 if count is 0)
    /// - Min/Max: min/max if at least one value was seen, otherwise 0.0
    fn value(&self, agg: AggFn) -> f64 {
        match agg {
            AggFn::Sum => self.sum,
            AggFn::Count => self.count as f64,
            AggFn::Avg => {
                if self.count == 0 { 0.0 } else { self.sum / self.count as f64 }
            }
            AggFn::Min => if self.seen { self.min } else { 0.0 },
            AggFn::Max => if self.seen { self.max } else { 0.0 },
        }
    }
}

/// Program entry point: parse CLI, run core logic, and report errors.
fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprintln!("Error: {e:?}");
        std::process::exit(1);
    }
}

/// Executes the core workflow for reading the CSV and producing summaries.
///
/// Steps:
/// 1) Validate arguments regarding `--values` and `--agg count`.
/// 2) Open CSV using the provided delimiter and read headers.
/// 3) Build a header index for fast column lookup by name.
/// 4) Depending on presence of `--columns`, run either simple group-by or a full pivot.
/// 5) Print results and optionally render a chart.
fn run(cli: Cli) -> Result<()> {
    // Validate that a value column is present unless we are doing a pure row count.
    if cli.agg != AggFn::Count && cli.values.is_none() {
        return Err(anyhow!("--values is required unless --agg count"));
    }

    // Determine the delimiter byte from the provided string (default ',').
    let delim = cli
        .delimiter
        .as_bytes()
        .first()
        .copied()
        .unwrap_or(b',');

    // Build a CSV reader with headers and flexible row length.
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .delimiter(delim)
        .from_path(&cli.input)
        .with_context(|| format!("Failed to open CSV at {:?}", &cli.input))?;

    // Read headers and map header name -> index for lookups.
    let headers = rdr
        .headers()
        .context("Failed to read CSV headers")?
        .clone();
    let header_idx = build_header_index(&headers);

    // Local copies of the CLI-selected fields.
    let row_fields = cli.rows.clone();
    let col_field = cli.columns.clone();
    let val_field = cli.values.clone();

    if let Some(col_name) = &col_field {
        // Pivot mode: rows become keys, `col_name` values become columns.
        // Column index for the pivot dimension.
        let col_idx = *header_idx
            .get(col_name)
            .ok_or_else(|| anyhow!("Column field '{col_name}' not found in CSV"))?;

        // Index of the value column (if needed by the aggregation).
        let val_idx = if cli.agg == AggFn::Count {
            None
        } else {
            let val_name = val_field.as_ref().unwrap();
            Some(*header_idx.get(val_name).ok_or_else(|| {
                anyhow!("Value field '{val_name}' not found in CSV")
            })?)
        };

        // Nested aggregation map: RowKey -> (ColumnValue -> Agg)
        let mut data: HashMap<String, HashMap<String, Agg>> = HashMap::new();
        // Track all distinct column values to keep consistent output order.
        let mut all_cols: BTreeSet<String> = BTreeSet::new();

        for rec in rdr.records() {
            let rec = rec?;
            // Build the composite row key and fetch the pivot column value.
            let key = make_row_key(&rec, &row_fields, &header_idx)?;
            let col_val = rec.get(col_idx).unwrap_or("").to_string();
            all_cols.insert(col_val.clone());

            let entry = data.entry(key).or_default();
            let agg = entry.entry(col_val).or_default();

            if cli.agg == AggFn::Count {
                agg.inc_count();
            } else if let Some(vi) = val_idx {
                if let Some(v) = parse_value(rec.get(vi)) {
                    agg.add_value(v);
                }
            }
        }

        // Flatten into printable rows and compute a per-row total for sorting.
        let mut rows: Vec<(String, Vec<(String, f64)>, f64)> = Vec::new();
        let cols: Vec<String> = all_cols.into_iter().collect();
        for (row_key, col_map) in data.into_iter() {
            let mut vals_for_row: Vec<(String, f64)> = Vec::new();
            let mut row_total = 0.0;
            for c in &cols {
                let v = col_map
                    .get(c)
                    .map(|a| a.value(cli.agg))
                    .unwrap_or(0.0);
                row_total += v;
                vals_for_row.push((c.clone(), v));
            }
            rows.push((row_key, vals_for_row, row_total));
        }

        sort_rows(&mut rows, cli.sort);
        if let Some(limit) = cli.limit { rows.truncate(limit); }

        match cli.out {
            OutputFmt::Table => print_pivot_table(&rows, &cols, cli.agg),
            OutputFmt::Csv => print_pivot_csv(&rows, &cols, cli.agg),
        }

        if cli.chart != ChartType::None {
            eprintln!("Charting is only supported for simple group-by (no --columns). Skipping chart.");
        }
    } else {
        // Simple group-by (no pivot columns).
        // Index of the value column (if needed by the aggregation).
        let val_idx = if cli.agg == AggFn::Count {
            None
        } else {
            let val_name = val_field.as_ref().unwrap();
            Some(*header_idx.get(val_name).ok_or_else(|| {
                anyhow!("Value field '{val_name}' not found in CSV")
            })?)
        };

        // Aggregation map: RowKey -> Agg
        let mut data: HashMap<String, Agg> = HashMap::new();
        for rec in rdr.records() {
            let rec = rec?;
            // Build the composite row key from the requested `rows` fields.
            let key = make_row_key(&rec, &row_fields, &header_idx)?;

            let entry = data.entry(key).or_default();
            if cli.agg == AggFn::Count {
                entry.inc_count();
            } else if let Some(vi) = val_idx {
                if let Some(v) = parse_value(rec.get(vi)) {
                    entry.add_value(v);
                }
            }
        }

        let mut rows: Vec<(String, f64)> = data
            .into_iter()
            .map(|(k, a)| (k, a.value(cli.agg)))
            .collect();
        sort_rows_simple(&mut rows, cli.sort);
        if let Some(limit) = cli.limit { rows.truncate(limit); }

        match cli.out {
            OutputFmt::Table => print_group_table(&rows, cli.agg),
            OutputFmt::Csv => print_group_csv(&rows, cli.agg),
        }

        if cli.chart != ChartType::None {
            if cli.rows.len() == 1 {
                if rows.is_empty() {
                    eprintln!("No data to chart; skipping.");
                } else {
                    let img_path = chart_output_path(&cli);
                    draw_bar_chart(&rows, &img_path, &cli)?;
                    println!("Chart saved to {}", img_path.display());
                }
            } else {
                eprintln!("Charts currently supported only when --rows has exactly 1 field.");
            }
        }
    }

    Ok(())
}

/// Builds a map from header name to its column index for fast lookups.
fn build_header_index(headers: &StringRecord) -> HashMap<String, usize> {
    headers
        .iter()
        .enumerate()
        .map(|(i, h)| (h.to_string(), i))
        .collect()
}

/// Constructs a composite row key (e.g., "Region | Category") based on the requested fields.
///
/// Returns "TOTAL" when no row fields are specified.
fn make_row_key(
    rec: &StringRecord,
    row_fields: &[String],
    header_idx: &HashMap<String, usize>,
) -> Result<String> {
    if row_fields.is_empty() {
        return Ok("TOTAL".to_string());
    }
    let mut parts = Vec::with_capacity(row_fields.len());
    for rf in row_fields {
        let idx = *header_idx
            .get(rf)
            .ok_or_else(|| anyhow!("Row field '{rf}' not found in CSV"))?;
        parts.push(rec.get(idx).unwrap_or("").to_string());
    }
    Ok(parts.join(" | "))
}

/// Attempts to parse an optional string as f64. Returns None for blank or invalid cells.
fn parse_value(s: Option<&str>) -> Option<f64> {
    s.and_then(|x| x.trim().parse::<f64>().ok())
}

/// Sorts pivot rows by their computed row total, honoring the requested sort order.
fn sort_rows(rows: &mut Vec<(String, Vec<(String, f64)>, f64)>, order: SortOrder) {
    match order {
        SortOrder::Asc => rows.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::Desc => rows.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::None => {}
    }
}

/// Sorts simple group-by rows by their aggregated value, honoring the requested sort order.
fn sort_rows_simple(rows: &mut Vec<(String, f64)>, order: SortOrder) {
    match order {
        SortOrder::Asc => rows.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::Desc => rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::None => {}
    }
}

/// Prints a Markdown-like table for simple group-by results to stdout.
fn print_group_table(rows: &[(String, f64)], agg: AggFn) {
    let h1 = "Key";
    let h2 = format!("{:?}", agg);
    println!("| {} | {} |", h1, h2);
    println!("| --- | --- |");
    for (k, v) in rows {
        println!("| {} | {} |", k, format_val(*v));
    }
}

/// Prints simple group-by results as CSV to stdout.
fn print_group_csv(rows: &[(String, f64)], agg: AggFn) {
    println!("Key,{:?}", agg);
    for (k, v) in rows {
        println!("{},{}", escape_csv(k), v);
    }
}

/// Prints a Markdown-like table for pivot results to stdout.
fn print_pivot_table(rows: &[(String, Vec<(String, f64)>, f64)], cols: &[String], _agg: AggFn) {
    // Header
    print!("| Key |");
    for c in cols {
        print!(" {} |", c);
    }
    println!();
    // Divider
    print!("| --- |");
    for _ in cols {
        print!(" --- |");
    }
    println!();
    // Rows
    for (k, vals, _) in rows {
        print!("| {} |", k);
        for (_, v) in vals {
            print!(" {} |", format_val(*v));
        }
        println!();
    }
}

/// Prints pivot results as CSV to stdout.
fn print_pivot_csv(rows: &[(String, Vec<(String, f64)>, f64)], cols: &[String], agg: AggFn) {
    print!("Key");
    for c in cols {
        print!(",{}", escape_csv(c));
    }
    println!();

    for (k, vals, _) in rows {
        print!("{}", escape_csv(k));
        for (_, v) in vals {
            print!(",{}", v);
        }
        println!();
    }
}

/// Escapes a cell for CSV output by quoting when needed and doubling quotes inside.
fn escape_csv(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') { 
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Formats a numeric value for table output (adds fixed precision for larger numbers).
fn format_val(v: f64) -> String {
    if v.abs() >= 1000.0 {
        format!("{:.2}", v)
    } else {
        format!("{}", v)
    }
}

/// Computes the output file path for a chart image when not explicitly provided.
fn chart_output_path(cli: &Cli) -> PathBuf {
    if let Some(p) = &cli.chart_output { return p.clone(); }
    let stem = cli
        .input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("chart");
    let fname = format!("{}_{}_chart.png", stem, format!("{:?}", cli.agg).to_lowercase());
    Path::new(&fname).to_path_buf()
}

/// Draws a basic vertical bar chart for simple group-by results using Plotters.
///
/// - `rows`: pairs of (category key, aggregated value)
/// - `path`: where to save the PNG image
/// - `cli`: used for settings like `chart_top` and labeling
fn draw_bar_chart(rows: &[(String, f64)], path: &Path, cli: &Cli) -> Result<()> {
    // Limit number of bars drawn.
    let top_n = cli.chart_top.min(rows.len());
    let data = &rows[..top_n];
    if data.is_empty() {
        eprintln!("No data to chart; skipping.");
        return Ok(());
    }

    // Ensure parent directory exists if provided.
    if let Some(parent) = path.parent() { if !parent.as_os_str().is_empty() { fs::create_dir_all(parent).ok(); } }

    let root = BitMapBackend::new(path, (1000, 600)).into_drawing_area();
    root.fill(&WHITE)?;

    // Compute Y-axis bounds with a small headroom, supporting negatives.
    let (min_v, max_v) = data
        .iter()
        .map(|(_, v)| *v)
        .fold((0.0_f64, 0.0_f64), |(mn, mx), v| (mn.min(v), mx.max(v)));
    let y_min = if min_v >= 0.0 { 0.0 } else { min_v * 1.1 };
    let y_max = if max_v <= 0.0 { 1.0 } else { max_v * 1.1 };

    // Capture labels for the X-axis.
    let x_labels: Vec<String> = data.iter().map(|(k, _)| k.clone()).collect();

    let mut chart = ChartBuilder::on(&root)
        .margin(20)
        .caption("Pivot Chart", ("sans-serif", 24))
        .set_label_area_size(LabelAreaPosition::Left, 60)
        .set_label_area_size(LabelAreaPosition::Bottom, 120)
        .build_cartesian_2d(0..(data.len() as i32), y_min..y_max)?;

    chart.configure_mesh()
        .x_labels(data.len())
        .x_label_formatter(&|i| x_labels.get(*i as usize).cloned().unwrap_or_default())
        .y_desc(format!("{:?}", cli.agg))
        .axis_desc_style(("sans-serif", 16))
        .label_style(("sans-serif", 14))
        .draw()?;

    // Draw bars as rectangles occupying [i, i+1) along X for each category.
    chart.draw_series((0..data.len()).map(|i| {
        let v = data[i].1;
        Rectangle::new(
            [
                (i as i32, 0.0_f64),
                ((i as i32 + 1), v),
            ],
            BLUE.filled(),
        )
    }))?;

    root.present()?;
    Ok(())
}
