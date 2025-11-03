use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use csv::StringRecord;
use eframe::egui;
use eframe::epi;
use egui::{ComboBox, RichText};
use plotters::prelude::*;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum AggFn {
    Sum,
    Count,
    Avg,
    Min,
    Max,
}

impl AggFn {
    fn variants() -> &'static [AggFn] {
        &[AggFn::Sum, AggFn::Count, AggFn::Avg, AggFn::Min, AggFn::Max]
    }
    fn as_str(&self) -> &'static str {
        match self {
            AggFn::Sum => "sum",
            AggFn::Count => "count",
            AggFn::Avg => "avg",
            AggFn::Min => "min",
            AggFn::Max => "max",
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum SortOrder {
    Asc,
    Desc,
    None,
}

impl SortOrder {
    fn variants() -> &'static [SortOrder] { &[SortOrder::Asc, SortOrder::Desc, SortOrder::None] }
    fn as_str(&self) -> &'static str {
        match self { SortOrder::Asc => "asc", SortOrder::Desc => "desc", SortOrder::None => "none" }
    }
}

#[derive(Clone, Debug, Default)]
struct Agg {
    sum: f64,
    count: u64,
    min: f64,
    max: f64,
    seen: bool,
}

impl Agg {
    fn add_value(&mut self, v: f64) {
        self.sum += v;
        self.count += 1;
        if !self.seen {
            self.min = v;
            self.max = v;
            self.seen = true;
        } else {
            if v < self.min { self.min = v; }
            if v > self.max { self.max = v; }
        }
    }
    fn inc_count(&mut self) { self.count += 1; }
    fn value(&self, agg: AggFn) -> f64 {
        match agg {
            AggFn::Sum => self.sum,
            AggFn::Count => self.count as f64,
            AggFn::Avg => if self.count == 0 { 0.0 } else { self.sum / self.count as f64 },
            AggFn::Min => if self.seen { self.min } else { 0.0 },
            AggFn::Max => if self.seen { self.max } else { 0.0 },
        }
    }
}

struct PivotGuiApp {
    input_path: Option<PathBuf>,
    delimiter: String,

    headers: Vec<String>,
    rows_selected: Vec<bool>,
    columns_idx: Option<usize>,
    values_idx: Option<usize>,

    agg: AggFn,
    sort: SortOrder,
    limit: Option<usize>,
    chart_top: usize,

    last_error: Option<String>,

    simple_rows: Vec<(String, f64)>,
    pivot_rows: Vec<(String, Vec<(String, f64)>, f64)>,
    pivot_cols: Vec<String>,
}

impl PivotGuiApp {
    fn new() -> Self {
        Self {
            input_path: None,
            delimiter: ",".to_string(),
            headers: Vec::new(),
            rows_selected: Vec::new(),
            columns_idx: None,
            values_idx: None,
            agg: AggFn::Sum,
            sort: SortOrder::Desc,
            limit: None,
            chart_top: 20,
            last_error: None,
            simple_rows: Vec::new(),
            pivot_rows: Vec::new(),
            pivot_cols: Vec::new(),
        }
    }

    fn load_headers(&mut self) {
        self.last_error = None;
        self.headers.clear();
        self.rows_selected.clear();
        self.columns_idx = None;
        self.values_idx = None;
        if let Some(path) = &self.input_path {
            let delim = self.delimiter.as_bytes().first().copied().unwrap_or(b',');
            let mut rdr = csv::ReaderBuilder::new()
                .has_headers(true)
                .flexible(true)
                .delimiter(delim)
                .from_path(path);
            match rdr {
                Ok(mut r) => {
                    match r.headers() {
                        Ok(h) => {
                            self.headers = h.iter().map(|s| s.to_string()).collect();
                            self.rows_selected = vec![false; self.headers.len()];
                        }
                        Err(e) => self.last_error = Some(format!("Failed to read headers: {e}")),
                    }
                }
                Err(e) => self.last_error = Some(format!("Failed to open CSV: {e}")),
            }
        }
    }

    fn compute(&mut self) {
        self.last_error = None;
        self.simple_rows.clear();
        self.pivot_rows.clear();
        self.pivot_cols.clear();

        let Some(path) = &self.input_path else { self.last_error = Some("Select a CSV file".into()); return; };
        if self.agg != AggFn::Count && self.values_idx.is_none() { self.last_error = Some("Select a values column or use Count".into()); return; }

        let delim = self.delimiter.as_bytes().first().copied().unwrap_or(b',');
        let mut rdr = match csv::ReaderBuilder::new()
            .has_headers(true)
            .flexible(true)
            .delimiter(delim)
            .from_path(path)
        {
            Ok(r) => r,
            Err(e) => { self.last_error = Some(format!("Failed to open CSV: {e}")); return; }
        };
        let headers = match rdr.headers() { Ok(h) => h.clone(), Err(e) => { self.last_error = Some(format!("Failed to read headers: {e}")); return; } };
        let header_idx = build_header_index(&headers);

        let row_fields: Vec<String> = self.headers.iter().enumerate().filter_map(|(i, h)| if self.rows_selected.get(i).copied().unwrap_or(false) { Some(h.clone()) } else { None }).collect();

        if let Some(col_idx) = self.columns_idx {
            let col_name = self.headers.get(col_idx).cloned().unwrap_or_default();
            let val_idx_opt = if self.agg == AggFn::Count { None } else { self.values_idx };

            let mut data: HashMap<String, HashMap<String, Agg>> = HashMap::new();
            let mut all_cols: BTreeSet<String> = BTreeSet::new();

            for rec in rdr.records() {
                match rec {
                    Ok(rec) => {
                        let key = match make_row_key(&rec, &row_fields, &header_idx) { Ok(k) => k, Err(e) => { self.last_error = Some(e.to_string()); return; } };
                        let col_val = rec.get(col_idx).unwrap_or("").to_string();
                        all_cols.insert(col_val.clone());
                        let entry = data.entry(key).or_default();
                        let agg = entry.entry(col_val).or_default();
                        if self.agg == AggFn::Count {
                            agg.inc_count();
                        } else if let Some(vi) = val_idx_opt {
                            if let Some(v) = parse_value(rec.get(vi)) { agg.add_value(v); }
                        }
                    }
                    Err(e) => { self.last_error = Some(format!("CSV read error: {e}")); return; }
                }
            }

            let mut rows: Vec<(String, Vec<(String, f64)>, f64)> = Vec::new();
            let cols: Vec<String> = all_cols.into_iter().collect();
            for (row_key, col_map) in data.into_iter() {
                let mut vals_for_row: Vec<(String, f64)> = Vec::new();
                let mut row_total = 0.0;
                for c in &cols {
                    let v = col_map.get(c).map(|a| a.value(self.agg)).unwrap_or(0.0);
                    row_total += v;
                    vals_for_row.push((c.clone(), v));
                }
                rows.push((row_key, vals_for_row, row_total));
            }
            sort_rows(&mut rows, self.sort);
            if let Some(limit) = self.limit { rows.truncate(limit); }

            self.pivot_rows = rows;
            self.pivot_cols = cols;
        } else {
            let val_idx_opt = if self.agg == AggFn::Count { None } else { self.values_idx };
            let mut data: HashMap<String, Agg> = HashMap::new();
            for rec in rdr.records() {
                match rec {
                    Ok(rec) => {
                        let key = match make_row_key(&rec, &row_fields, &header_idx) { Ok(k) => k, Err(e) => { self.last_error = Some(e.to_string()); return; } };
                        let entry = data.entry(key).or_default();
                        if self.agg == AggFn::Count {
                            entry.inc_count();
                        } else if let Some(vi) = val_idx_opt {
                            if let Some(v) = parse_value(rec.get(vi)) { entry.add_value(v); }
                        }
                    }
                    Err(e) => { self.last_error = Some(format!("CSV read error: {e}")); return; }
                }
            }
            let mut rows: Vec<(String, f64)> = data.into_iter().map(|(k, a)| (k, a.value(self.agg))).collect();
            sort_rows_simple(&mut rows, self.sort);
            if let Some(limit) = self.limit { rows.truncate(limit); }
            self.simple_rows = rows;
        }
    }

    fn export_chart_png(&mut self) {
        if self.simple_rows.is_empty() { self.last_error = Some("No simple group-by results to chart".into()); return; }
        if self.headers.iter().enumerate().filter(|(i, _)| self.rows_selected.get(*i).copied().unwrap_or(false)).count() != 1 {
            self.last_error = Some("Charts supported only when exactly 1 row field is selected".into());
            return;
        }
        if let Some(path) = rfd::FileDialog::new().set_title("Save Chart PNG").add_filter("PNG", &["png"]).save_file() {
            if let Err(e) = draw_bar_chart(&self.simple_rows, &path, self.agg, self.chart_top) {
                self.last_error = Some(format!("Chart error: {e}"));
            }
        }
    }
}

impl epi::App for PivotGuiApp {
    fn name(&self) -> &str { "Rust Pivot Table (GUI)" }

    fn update(&mut self, ctx: &egui::Context, _frame: &epi::Frame) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Open CSV...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).pick_file() {
                        self.input_path = Some(path);
                        self.load_headers();
                    }
                }
                ui.label(match &self.input_path { Some(p) => p.display().to_string(), None => "No file selected".into() });
                ui.separator();
                ui.label("Delimiter");
                ui.text_edit_singleline(&mut self.delimiter);
                if ui.button("Reload headers").clicked() { self.load_headers(); }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(err) = &self.last_error { ui.colored_label(egui::Color32::RED, err); }

            if !self.headers.is_empty() {
                ui.heading("Pivot Configuration");
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Rows").strong());
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            for (i, h) in self.headers.iter().enumerate() {
                                let mut val = self.rows_selected[i];
                                if ui.checkbox(&mut val, h).changed() { self.rows_selected[i] = val; }
                            }
                        });
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Columns").strong());
                        ComboBox::from_id_source("columns_combo")
                            .selected_text(self.columns_idx.map(|i| self.headers[i].clone()).unwrap_or_else(|| "None".into()))
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(self.columns_idx.is_none(), "None").clicked() { self.columns_idx = None; }
                                for (i, h) in self.headers.iter().enumerate() {
                                    if ui.selectable_label(self.columns_idx == Some(i), h).clicked() { self.columns_idx = Some(i); }
                                }
                            });
                        ui.add_space(8.0);
                        ui.label(RichText::new("Values").strong());
                        let mut values_disabled = self.agg == AggFn::Count;
                        ui.add_enabled_ui(!values_disabled, |ui| {
                            ComboBox::from_id_source("values_combo")
                                .selected_text(self.values_idx.map(|i| self.headers[i].clone()).unwrap_or_else(|| "None".into()))
                                .show_ui(ui, |ui| {
                                    if ui.selectable_label(self.values_idx.is_none(), "None").clicked() { self.values_idx = None; }
                                    for (i, h) in self.headers.iter().enumerate() {
                                        if ui.selectable_label(self.values_idx == Some(i), h).clicked() { self.values_idx = Some(i); }
                                    }
                                });
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label("Agg");
                            ComboBox::from_id_source("agg_combo")
                                .selected_text(self.agg.as_str())
                                .show_ui(ui, |ui| {
                                    for v in AggFn::variants() {
                                        if ui.selectable_label(self.agg == *v, v.as_str()).clicked() { self.agg = *v; }
                                    }
                                });
                            ui.label("Sort");
                            ComboBox::from_id_source("sort_combo")
                                .selected_text(self.sort.as_str())
                                .show_ui(ui, |ui| {
                                    for v in SortOrder::variants() {
                                        if ui.selectable_label(self.sort == *v, v.as_str()).clicked() { self.sort = *v; }
                                    }
                                });
                        });
                        ui.horizontal(|ui| {
                            ui.label("Limit");
                            let mut lim = self.limit.unwrap_or(0);
                            let resp = ui.add(egui::DragValue::new(&mut lim).clamp_range(0..=100000));
                            if resp.changed() { self.limit = if lim == 0 { None } else { Some(lim) }; }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Chart top N");
                            ui.add(egui::DragValue::new(&mut self.chart_top).clamp_range(1..=1000));
                        });
                        if ui.button("Compute").clicked() { self.compute(); }
                    });
                });

                ui.separator();
                ui.heading("Results");
                if self.columns_idx.is_some() && !self.pivot_cols.is_empty() {
                    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                        egui::Grid::new("pivot_table").spacing([12.0, 6.0]).show(ui, |ui| {
                            ui.label(RichText::new("Key").strong());
                            for c in &self.pivot_cols { ui.label(RichText::new(c).strong()); }
                            ui.end_row();
                            for (k, vals, _) in &self.pivot_rows {
                                ui.label(k);
                                for (_, v) in vals { ui.label(format_val(*v)); }
                                ui.end_row();
                            }
                        });
                    });
                } else if !self.simple_rows.is_empty() {
                    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                        egui::Grid::new("simple_table").spacing([12.0, 6.0]).show(ui, |ui| {
                            ui.label(RichText::new("Key").strong());
                            ui.label(RichText::new(self.agg.as_str()).strong());
                            ui.end_row();
                            for (k, v) in &self.simple_rows {
                                ui.label(k);
                                ui.label(format_val(*v));
                                ui.end_row();
                            }
                        });
                    });
                    ui.add_space(8.0);
                    if ui.button("Export Chart PNG...").clicked() { self.export_chart_png(); }
                }
            } else {
                ui.label("Select a CSV and click 'Reload headers'.");
            }
        });
    }
}

fn build_header_index(headers: &StringRecord) -> HashMap<String, usize> {
    headers.iter().enumerate().map(|(i, h)| (h.to_string(), i)).collect()
}

fn make_row_key(rec: &StringRecord, row_fields: &[String], header_idx: &HashMap<String, usize>) -> Result<String, String> {
    if row_fields.is_empty() { return Ok("TOTAL".to_string()); }
    let mut parts = Vec::with_capacity(row_fields.len());
    for rf in row_fields {
        let idx = *header_idx.get(rf).ok_or_else(|| format!("Row field '{rf}' not found in CSV"))?;
        parts.push(rec.get(idx).unwrap_or("").to_string());
    }
    Ok(parts.join(" | "))
}

fn parse_value(s: Option<&str>) -> Option<f64> { s.and_then(|x| x.trim().parse::<f64>().ok()) }

fn sort_rows(rows: &mut Vec<(String, Vec<(String, f64)>, f64)>, order: SortOrder) {
    match order {
        SortOrder::Asc => rows.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::Desc => rows.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::None => {}
    }
}

fn sort_rows_simple(rows: &mut Vec<(String, f64)>, order: SortOrder) {
    match order {
        SortOrder::Asc => rows.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::Desc => rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)),
        SortOrder::None => {}
    }
}

fn format_val(v: f64) -> String { if v.abs() >= 1000.0 { format!("{:.2}", v) } else { format!("{}", v) } }

fn draw_bar_chart(rows: &[(String, f64)], path: &Path, agg: AggFn, chart_top: usize) -> Result<(), String> {
    let top_n = chart_top.min(rows.len());
    let data = &rows[..top_n];
    if let Some(parent) = path.parent() { if !parent.as_os_str().is_empty() { let _ = fs::create_dir_all(parent); } }

    let root = BitMapBackend::new(path, (1000, 600)).into_drawing_area();
    root.fill(&WHITE).map_err(|e| e.to_string())?;

    let y_max = data.iter().map(|(_, v)| *v).fold(0.0_f64, |a, b| a.max(b));
    let y_max = if y_max <= 0.0 { 1.0 } else { y_max * 1.1 };

    let x_labels: Vec<String> = data.iter().map(|(k, _)| k.clone()).collect();

    let mut chart = ChartBuilder::on(&root)
        .margin(20)
        .caption("Pivot Chart", ("sans-serif", 24))
        .set_label_area_size(LabelAreaPosition::Left, 60)
        .set_label_area_size(LabelAreaPosition::Bottom, 120)
        .build_cartesian_2d(0..(data.len() as i32), 0.0_f64..y_max)
        .map_err(|e| e.to_string())?;

    chart.configure_mesh()
        .x_labels(data.len())
        .x_label_formatter(&|i| x_labels.get(*i as usize).cloned().unwrap_or_default())
        .y_desc(match agg { AggFn::Sum => "sum", AggFn::Count => "count", AggFn::Avg => "avg", AggFn::Min => "min", AggFn::Max => "max" })
        .axis_desc_style(("sans-serif", 16))
        .label_style(("sans-serif", 14))
        .draw()
        .map_err(|e| e.to_string())?;

    chart.draw_series((0..data.len()).map(|i| {
        let v = data[i].1;
        Rectangle::new([(i as i32, 0.0_f64), ((i as i32 + 1), v)], BLUE.filled())
    })).map_err(|e| e.to_string())?;

    root.present().map_err(|e| e.to_string())
}

fn main() {
    let options = eframe::NativeOptions::default();
    eframe::run_native(Box::new(PivotGuiApp::new()), options);
}
