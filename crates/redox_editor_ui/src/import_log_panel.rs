//! Import log tab (EDT-B4 step 4).

use redox_editor_assets::{ImportLogFilter, ImportLogModel, ImportLogStatus};

/// Panel showing import queue history.
pub struct ImportLogPanel {
    /// Filter selection mirrored for egui widgets.
    filter: ImportLogFilter,
    /// Path the browser asked to focus.
    pub focus_path: Option<String>,
    reveal_requested: bool,
}

/// Keep the Retry action tied to the job that actually failed.
pub enum ImportLogRetry {
    Import(String),
    Ktx2Encode(String),
}

impl ImportLogPanel {
    /// Creates the panel shell; render with [`Self::show`].
    pub fn new() -> Self {
        Self {
            filter: ImportLogFilter::default(),
            focus_path: None,
            reveal_requested: false,
        }
    }

    /// Highlights and reveals the latest event for this exact source or output path.
    pub fn focus(&mut self, path: impl Into<String>) {
        self.focus_path = Some(path.into());
        self.reveal_requested = true;
    }

    /// Renders the log; returns a path to retry when the user clicks Retry.
    pub fn show(&mut self, ui: &mut egui::Ui, model: &mut ImportLogModel) -> Option<ImportLogRetry> {
        let target = self.focus_path.as_deref().and_then(|path| {
            model.all().iter()
                .filter(|row| row.path == path || row.encode_source.as_deref() == Some(path))
                .max_by_key(|row| (row.path == path, row.seq))
                .map(|row| row.seq)
        });
        let reveal = self.reveal_requested && target.is_some();
        if reveal {
            model.set_filter(self.filter);
            if !model.visible().iter().any(|row| Some(row.seq) == target) {
                self.filter = ImportLogFilter::All;
            }
            self.reveal_requested = false;
        }
        ui.horizontal(|ui| {
            ui.label("Filter");
            ui.selectable_value(&mut self.filter, ImportLogFilter::All, "all");
            ui.selectable_value(&mut self.filter, ImportLogFilter::Active, "active");
            ui.selectable_value(&mut self.filter, ImportLogFilter::Problems, "problems");
        });
        model.set_filter(self.filter);
        let mut retry = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for row in model.visible() {
                let highlight = Some(row.seq) == target;
                let label = if let Some(source) = &row.encode_source {
                    format!("{source} → {} (KTX2 encode) · {}", row.path, status_label(&row.status))
                } else {
                    format!("{} · {}", row.path, status_label(&row.status))
                };
                ui.horizontal(|ui| {
                    let item = ui.selectable_label(highlight, label);
                    if highlight && reveal {
                        item.scroll_to_me(Some(egui::Align::Center));
                    }
                    if let ImportLogStatus::Failed(message) = &row.status {
                        item.on_hover_text(message);
                    }
                    if matches!(
                        row.status,
                        ImportLogStatus::Failed(_) | ImportLogStatus::Cancelled
                    ) && ui.button("Retry").clicked()
                    {
                        retry = Some(match &row.encode_source {
                            Some(source) => ImportLogRetry::Ktx2Encode(source.clone()),
                            None => ImportLogRetry::Import(row.path.clone()),
                        });
                    }
                });
            }
        });
        retry
    }
}

impl Default for ImportLogPanel {
    fn default() -> Self {
        Self::new()
    }
}

fn status_label(status: &ImportLogStatus) -> &'static str {
    match status {
        ImportLogStatus::Queued => "queued",
        ImportLogStatus::Started => "started",
        ImportLogStatus::Progress(_) => "progress",
        ImportLogStatus::Finished => "finished",
        ImportLogStatus::Failed(_) => "failed",
        ImportLogStatus::Cancelled => "cancelled",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, RawInput, Rect, Vec2, epaint::Shape};
    use redox_asset::AssetGuid;
    use redox_editor_assets::{DerivedStatus, ImportEvent};

    fn shows(shape: &Shape, text: &str) -> bool {
        match shape {
            Shape::Text(label) => label.galley.job.text.starts_with(text),
            Shape::Vec(shapes) => shapes.iter().any(|shape| shows(shape, text)),
            _ => false,
        }
    }

    #[test]
    fn show_in_log_reveals_a_filtered_namesake_and_stops_overriding_the_filter() {
        let mut panel = ImportLogPanel::new();
        let mut model = ImportLogModel::new();
        let selected = "b/Tile.png";
        let peer = "a/Tile.png";
        model.ingest(selected, AssetGuid(1), &ImportEvent::Started {
            path: selected.into(), guid: AssetGuid(1),
        });
        model.ingest(peer, AssetGuid(2), &ImportEvent::Failed {
            path: peer.into(), guid: AssetGuid(2), message: "unsupported".into(),
        });
        panel.filter = ImportLogFilter::Problems;
        let ctx = egui::Context::default();
        let frame = |panel: &mut ImportLogPanel, model: &mut ImportLogModel| {
            let mut output = ctx.run_ui(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.,480.))),
                ..Default::default()
            }, |ui| { assert!(panel.show(ui, model).is_none()); });
            output.textures_delta.clear();
            output
        };
        let has = |output: &egui::FullOutput, text| output.shapes.iter().any(|s| shows(&s.shape, text));
        let initial = frame(&mut panel, &mut model);
        assert!(has(&initial, "a/Tile.png · failed"));
        assert!(!has(&initial, "b/Tile.png · started"));
        panel.focus(selected);
        assert!(has(&frame(&mut panel, &mut model), "b/Tile.png · started"),
            "Show in Log must reveal the exact requested row despite a stale filter");
        panel.filter = ImportLogFilter::Problems;
        assert!(!has(&frame(&mut panel, &mut model), "b/Tile.png · started"),
            "later manual filtering must not be overridden");
        panel.focus("m/OnlySource.png");
        model.ingest_derived("m/OnlyOutput.ktx2", "m/OnlySource.png", AssetGuid(3), &DerivedStatus::Running);
        assert!(has(&frame(&mut panel, &mut model), "m/OnlySource.png → m/OnlyOutput.ktx2"));
    }
}
