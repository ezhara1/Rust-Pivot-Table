# Rust Pivot Table CLI

A fast Rust command-line tool to pivot CSVs, summarize by fields, and render quick charts.

## Build

- Requires Rust (stable). Install from https://rustup.rs
- Build: `cargo build --release`

## Usage

```
rust-pivot --input data.csv --rows Region --values Sales --agg sum --out table
rust-pivot --input data.csv --rows Region,Category --values Sales --agg avg --out csv
rust-pivot --input data.csv --rows Region --columns Product --values Sales --agg sum --out table
rust-pivot --input data.csv --rows Region --values Sales --agg sum --chart bar --chart-output sales_by_region.png
```

### Options

- `--input`: CSV file path
- `--rows`: Comma-separated row fields (0 or more). If none, aggregates overall as `TOTAL`.
- `--columns`: Optional column field to pivot across.
- `--values`: Numeric value field. Required unless `--agg count`.
- `--agg`: `sum | count | avg | min | max` (default `sum`).
- `--out`: `table | csv` (default `table`).
- `--delimiter`: CSV delimiter (default `,`).
- `--sort`: `asc | desc | none` (default `desc`).
- `--limit`: Limit number of output rows displayed.
- `--chart`: `none | bar` (default `none`). Only supported when no `--columns` and exactly one `--rows` field.
- `--chart-output`: PNG file output path. If omitted, a file name is derived from the input.
- `--chart-top`: Plot top N categories (default 20).

### Notes

- Non-numeric values in the `--values` column are skipped for numeric aggregations.
- For `--agg count`, `--values` is not required and every row counts as 1.
- Charts are basic vertical bar charts intended for a quick glance.

## Example

Given `data.csv`:

```
Region,Product,Sales
East,A,100
East,B,200
West,A,50
West,B,75
```

Pivot by Region and Product:

```
rust-pivot --input data.csv --rows Region --columns Product --values Sales --agg sum --out table
```

Produces a table like:

```
| Key   | A   | B   |
|-------|-----|-----|
| East  | 100 | 200 |
| West  | 50  | 75  |
```

Chart by Region:

```
rust-pivot --input data.csv --rows Region --values Sales --agg sum --chart bar --chart-output sales_by_region.png
```

## GUI

A native desktop GUI is available in a separate binary using egui/eframe.

### Run

```
cargo run --bin rust-pivot-gui
```

### Features

- Open CSV file via file picker.
- Configure delimiter.
- Choose row fields (multiple), optional columns field (pivot), values field (unless Count), aggregation, sort order, and row limit.
- Render results as a table (group-by or pivot).
- Export a bar chart (PNG) for simple group-by with exactly one row field.
