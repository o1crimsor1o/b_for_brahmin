//! In-game config controls backed by the same lossless document and validator as the TUI.

use super::{control_group, navigation_tab, primary_button};
use b_for_brahmin_tui::{
    about,
    in_game::{
        self,
        schema::{self, Kind},
        Node, NodeValue,
    },
    theme::Theme,
    tr, State,
};
use serde_json::Value;
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct ConfigTabs {
    pub(super) active: Option<usize>,
    locations: [Option<PathBuf>; in_game::CONFIGS.len()],
    editors: Vec<(PathBuf, InGameEditor)>,
}

impl ConfigTabs {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        state: &mut State,
        state_file: &Path,
        notice: &mut String,
        theme: &Theme,
    ) {
        let (entries, errors) = in_game::catalog(state, state_file);
        for error in errors {
            ui.label(error);
        }
        let ready = |index: usize| {
            entries.iter().any(|entry| {
                entry.selection.config == in_game::CONFIGS[index]
                    && entry.availability.path().is_some()
            })
        };
        let active = self.active.get_or_insert_with(|| {
            (0..in_game::CONFIGS.len())
                .find(|&index| ready(index))
                .unwrap_or(0)
        });
        control_group(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for (index, config) in in_game::CONFIGS.iter().enumerate() {
                    let available = ready(index);
                    let response = ui.add_enabled(
                        available,
                        navigation_tab(*active == index, config.name),
                    );
                    let availability = entries
                        .iter()
                        .find(|entry| entry.selection.config == *config);
                    let response = if let Some(entry) = availability {
                        response.on_disabled_hover_text(entry.availability.label())
                    } else {
                        response
                    };
                    if response.clicked() {
                        *active = index;
                    }
                }
            });
        });

        let config = in_game::CONFIGS[*active];
        let mut options = entries
            .iter()
            .filter(|entry| entry.selection.config == config)
            .filter_map(|entry| {
                entry
                    .availability
                    .path()
                    .map(|path| (path, &entry.selection))
            })
            .peekable();
        let Some((first_path, first_selection)) = options.next() else {
            let status = entries
                .iter()
                .find(|entry| entry.selection.config == config)
                .map_or(tr!("File missing"), |entry| entry.availability.label());
            ui.label(status);
            ui.monospace(config.file);
            ui.hyperlink_to(tr!("Source"), config.source);
            return;
        };
        let mut path = first_path;
        let mut selection = first_selection;
        if options.peek().is_some() {
            let options: Vec<_> = std::iter::once((first_path, first_selection))
                .chain(options)
                .collect();
            if let Some(selected) = &self.locations[*active] {
                if let Some(&(chosen, entry)) =
                    options.iter().find(|(candidate, _)| *candidate == selected)
                {
                    (path, selection) = (chosen, entry);
                }
            }
            egui::ComboBox::from_id_salt(("config-location", *active))
                .selected_text(path.display().to_string())
                .show_ui(ui, |ui| {
                    for (candidate, entry) in options {
                        if ui
                            .selectable_label(path == candidate, candidate.display().to_string())
                            .clicked()
                        {
                            (path, selection) = (candidate, entry);
                        }
                    }
                });
            self.locations[*active] = Some(path.to_owned());
        }

        self.editors
            .retain(|(key, editor)| key == path || editor.file.dirty());
        let mut editor = match self.editors.iter().position(|(key, _)| key == path) {
            Some(index) => self.editors.swap_remove(index).1,
            None => match in_game::Editor::open_selection(state, state_file, selection) {
                Ok(file) => InGameEditor::new(file),
                Err(error) => {
                    ui.monospace(path.display().to_string());
                    ui.label(format!("{error:#}"));
                    return;
                }
            },
        };
        if ui
            .push_id(path, |ui| editor.show(ui, state, state_file, notice, theme))
            .inner
        {
            self.editors.push((path.to_owned(), editor));
        }
    }
}

struct InGameEditor {
    file: in_game::Editor,
    raw: bool,
    filter: String,
    limb_filter: String,
    addition: Option<Addition>,
}

struct Addition {
    parent: Vec<String>,
    key: String,
    draft: String,
    format: AddFormat,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AddFormat {
    Text,
    Value,
    Limb,
    ConditionalLimb,
    LimbList,
}

enum Edit {
    Replace(Range<usize>, String),
    Add(Vec<String>),
    Remove(Vec<String>, usize),
}

impl InGameEditor {
    fn new(file: in_game::Editor) -> Self {
        Self {
            file,
            raw: false,
            filter: String::new(),
            limb_filter: String::new(),
            addition: None,
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        state: &mut State,
        state_file: &Path,
        notice: &mut String,
        theme: &Theme,
    ) -> bool {
        ui.monospace(self.file.path().display().to_string());
        ui.horizontal_wrapped(|ui| {
            if !self.file.config.source.is_empty() {
                ui.hyperlink_to(tr!("Source"), self.file.config.source);
            }
            if self.file.config.is_vats() {
                ui.hyperlink_to(tr!("Body part reference"), in_game::LIMB_REFERENCE);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add(navigation_tab(!self.raw, tr!("Settings"))).clicked() {
                self.raw = false;
            }
            if ui.add(navigation_tab(self.raw, tr!("Full file"))).clicked() {
                self.raw = true;
            }
        });
        ui.separator();

        let mut keep = true;
        let problems = self.file.validate();
        ui.horizontal_wrapped(|ui| {
            let valid = !problems.iter().any(|problem| problem.error);
            if ui
                .add_enabled(self.file.dirty() && valid, primary_button(ui, tr!("Save")))
                .clicked()
            {
                *notice = self
                    .file
                    .save(state, state_file)
                    .unwrap_or_else(|error| format!("{error:#}"));
            }
            if ui.button(tr!("Check format and values")).clicked() {
                *notice = if problems.is_empty() {
                    tr!("No problems found").into()
                } else {
                    problems
                        .iter()
                        .map(|problem| problem.text())
                        .collect::<Vec<_>>()
                        .join(" • ")
                };
            }
            ui.add_enabled_ui(!self.file.dirty(), |ui| {
                ui.menu_button(tr!("Backups"), |ui| {
                    self.backup_menu(ui, state_file, notice)
                });
            });
            if ui
                .button(if self.file.dirty() {
                    tr!("Discard changes")
                } else {
                    tr!("Refresh")
                })
                .clicked()
            {
                keep = false;
            }
        });
        ui.separator();
        if !problems.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("config-issues")
                .max_height(110.0)
                .show(ui, |ui| {
                    for problem in problems {
                        let color = if problem.error {
                            ui.visuals().error_fg_color
                        } else {
                            ui.visuals().warn_fg_color
                        };
                        ui.colored_label(color, problem.text());
                    }
                });
        }
        ui.add_space(8.0);
        if self.raw {
            self.full_file(ui, theme);
        } else {
            self.fields(ui, notice);
        }
        keep
    }

    fn backup_menu(&mut self, ui: &mut egui::Ui, state_file: &Path, notice: &mut String) {
        match self.file.backups(state_file) {
            Ok(backups) if backups.is_empty() => {
                ui.weak(tr!("No backups yet"));
            }
            Ok(backups) => {
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for backup in backups {
                            let name = backup
                                .file_stem()
                                .and_then(|name| name.to_str())
                                .unwrap_or_default();
                            let label = name.parse::<u128>().map_or_else(
                                |_| name.to_owned(),
                                |time| about::format_utc((time / 1_000_000_000) as u64),
                            );
                            if ui.button(label).on_hover_text(name).clicked() {
                                match self.file.backup_text(state_file, &backup) {
                                    Ok(text) => self.file.text = text,
                                    Err(error) => *notice = format!("{error:#}"),
                                }
                                ui.close();
                            }
                        }
                    });
            }
            Err(error) => {
                ui.label(format!("{error:#}"));
            }
        }
    }

    fn full_file(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
            let text = text.as_str();
            let mut job = egui::text::LayoutJob::default();
            let font = egui::FontId::monospace(15.0);
            for (range, token) in in_game::highlight(text) {
                let color = super::token_color(theme, token);
                job.append(
                    &text[range],
                    0.0,
                    egui::TextFormat {
                        font_id: font.clone(),
                        color,
                        ..Default::default()
                    },
                );
            }
            job.wrap.max_width = width;
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.file.text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(20)
                    .layouter(&mut layouter),
            );
        });
    }

    fn fields(&mut self, ui: &mut egui::Ui, notice: &mut String) {
        let Some(root) = in_game::document(&self.file.text)
            .filter(|node| matches!(node.value, NodeValue::Collection { .. }))
        else {
            ui.label(tr!("Use the full-file editor to fix the file."));
            return;
        };
        ui.horizontal_wrapped(|ui| {
            let filter_width = (ui.available_width() * 0.6).min(560.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(tr!("Filter fields"))
                    .desired_width(filter_width),
            );
            if ui.button(tr!("Add setting")).clicked() {
                self.begin_add(&root);
            }
        });
        if let Some(mut addition) = self.addition.take() {
            let (keep, result) = self.add_panel(ui, &root, &mut addition);
            if keep {
                self.addition = Some(addition);
            }
            match result {
                Some(Ok(text)) => {
                    self.file.text = text;
                    return;
                }
                Some(Err(error)) => *notice = format!("{error:#}"),
                None => {}
            }
        }
        let query = self.filter.trim().to_lowercase();
        let mut edits = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt(self.file.path())
            .show(ui, |ui| {
                self.render_children(ui, &root, &query, &mut edits);
            });
        if let Some(edit) = edits.into_iter().last() {
            match edit {
                Edit::Replace(span, value) => self.file.text.replace_range(span, &value),
                Edit::Add(path) => {
                    if let Some(parent) = root.at(&path) {
                        self.begin_add(parent);
                    }
                }
                Edit::Remove(path, index) => {
                    if let Some(text) = root
                        .at(&path)
                        .and_then(|parent| parent.remove(&self.file.text, index))
                    {
                        self.file.text = text;
                    }
                }
            }
        }
    }

    fn render_children(
        &mut self,
        ui: &mut egui::Ui,
        parent: &Node,
        query: &str,
        edits: &mut Vec<Edit>,
    ) {
        let NodeValue::Collection {
            array: parent_is_array,
            entries,
            ..
        } = &parent.value
        else {
            return;
        };
        for (index, entry) in entries.iter().enumerate() {
            let node = &entry.node;
            let definition = schema::definition(self.file.config, &node.path);
            let field_label = definition.map_or(node.label(), |(_, label, _)| label);
            let vats = self.file.config.is_vats();
            let target = vats.then(|| vats_rule_summary(node)).flatten();
            let is_rule_row = vats && *parent_is_array && parent.is_priority();
            let label = if is_rule_row {
                target.as_deref().unwrap_or(field_label)
            } else {
                field_label
            };
            let collection = matches!(node.value, NodeValue::Collection { .. });
            if !collection
                && !node.path.join(" ").to_lowercase().contains(query)
                && !label.to_lowercase().contains(query)
                && !target
                    .as_ref()
                    .is_some_and(|target| target.to_lowercase().contains(query))
            {
                continue;
            }
            ui.push_id(&node.path, |ui| match &node.value {
                NodeValue::Collection { array, entries, .. } => {
                    let title = if is_rule_row && target.is_some() {
                        label.to_owned()
                    } else if vats && !*array && node.is_priority() {
                        target.as_deref().map_or_else(
                            || label.to_owned(),
                            |target| format!("{label} · {target}"),
                        )
                    } else {
                        format!("{label} ({})", entries.len())
                    };
                    egui::CollapsingHeader::new(title)
                        .id_salt("collection")
                        .show_background(true)
                        .open((!query.is_empty()).then_some(true))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .button(if *array {
                                        tr!("Add item")
                                    } else {
                                        tr!("Add entry")
                                    })
                                    .clicked()
                                {
                                    edits.push(Edit::Add(node.path.clone()));
                                }
                                if self.file.config.is_vats()
                                    && !*array
                                    && node.is_priority()
                                    && ui.small_button(tr!("Make limb list")).clicked()
                                {
                                    edits.push(Edit::Replace(
                                        node.span.clone(),
                                        format!("[{}]", &self.file.text[node.span.clone()]),
                                    ));
                                }
                                if ui.small_button(tr!("Remove")).clicked() {
                                    edits.push(Edit::Remove(parent.path.clone(), index));
                                }
                            });
                            self.render_children(ui, node, query, edits);
                        });
                }
                NodeValue::Scalar(value) => {
                    let remove = setting_row(ui, label, &node.path.join(" / "), |ui| {
                        let kind = definition.map(|(_, _, kind)| kind);
                        let choice = schema::choices_for_array_value(self.file.config, &node.path);
                        if let Some(new) = edit_value(ui, value, kind, choice) {
                            if let Ok(raw) = serde_json::to_string(&new) {
                                edits.push(Edit::Replace(node.span.clone(), raw));
                            }
                        }
                        if self.file.config.is_vats() && node.is_limb() && value.is_string() {
                            ui.horizontal_wrapped(|ui| {
                                if let Some(limb) = limb_dropdown(ui, &mut self.limb_filter) {
                                    if let Ok(raw) = serde_json::to_string(&limb) {
                                        edits.push(Edit::Replace(node.span.clone(), raw));
                                    }
                                }
                                if node.is_priority()
                                    && ui.small_button(tr!("Make limb list")).clicked()
                                {
                                    edits.push(Edit::Replace(
                                        node.span.clone(),
                                        format!("[{}]", &self.file.text[node.span.clone()]),
                                    ));
                                }
                            });
                        }
                    });
                    if remove {
                        edits.push(Edit::Remove(parent.path.clone(), index));
                    }
                    ui.add_space(4.0);
                }
            });
        }
    }

    fn begin_add(&mut self, parent: &Node) {
        let NodeValue::Collection { array, entries, .. } = &parent.value else {
            return;
        };
        let vats_rule = self.file.config.is_vats()
            && ((*array && parent.is_priority()) || parent.path == ["priorities"]);
        let rule_array =
            *array && matches!(parent.label(), "configs" | "subconfigs" | "transferConfig");
        let default = entries
            .last()
            .map(|entry| &self.file.text[entry.node.span.clone()]);
        let (format, draft) = if vats_rule {
            // VATS rules are objects with a partName field. A bare string such
            // as "HEAD" is accepted by some older configs, but is not useful
            // as the default for creating a new editable rule.
            (AddFormat::Limb, "HEAD".into())
        } else if rule_array {
            (AddFormat::Value, safe_rule_default(default))
        } else if let Some(example) = default.filter(|_| *array) {
            if let Ok(Value::String(_)) = serde_json::from_str::<Value>(example) {
                (AddFormat::Text, String::new())
            } else {
                (AddFormat::Value, example.to_owned())
            }
        } else {
            (AddFormat::Text, String::new())
        };
        self.addition = Some(Addition {
            parent: parent.path.clone(),
            key: String::new(),
            draft,
            format,
        });
    }

    fn add_panel(
        &mut self,
        ui: &mut egui::Ui,
        root: &Node,
        addition: &mut Addition,
    ) -> (bool, Option<anyhow::Result<String>>) {
        let Some(parent) = root.at(&addition.parent) else {
            return (false, None);
        };
        let NodeValue::Collection { array, entries, .. } = &parent.value else {
            return (false, None);
        };
        let mut keep = true;
        let mut result = None;
        ui.group(|ui| {
            ui.strong(if parent.path.is_empty() { tr!("Add setting") } else { parent.label() });
            if !array {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr!("Name"));
                    ui.text_edit_singleline(&mut addition.key);
                    ui.menu_button(tr!("Known settings"), |ui| {
                        for (key, label, kind) in schema::additions(self.file.config, &parent.path) {
                            if entries.iter().any(|entry| entry.key.as_deref() == Some(key)) { continue; }
                            if ui.button(label).clicked() {
                                addition.key = key.to_owned();
                                addition.format = AddFormat::Value;
                                addition.draft = kind.default().to_string();
                                ui.close();
                            }
                        }
                    });
                });
            }
            let vats_rule = self.file.config.is_vats() && ((*array && parent.is_priority()) || parent.path == ["priorities"]);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut addition.format, AddFormat::Text, tr!("Text"));
                ui.selectable_value(&mut addition.format, AddFormat::Value, if self.file.config.is_vats() { "JSON5" } else { "JSON" });
                if vats_rule {
                    ui.selectable_value(&mut addition.format, AddFormat::Limb, tr!("Limb"));
                    ui.selectable_value(&mut addition.format, AddFormat::ConditionalLimb, tr!("Conditional limb"));
                    if !array { ui.selectable_value(&mut addition.format, AddFormat::LimbList, tr!("Limb list")); }
                }
            });
            if addition.format == AddFormat::Value {
                ui.add(egui::TextEdit::multiline(&mut addition.draft).code_editor().desired_rows(2).desired_width(f32::INFINITY));
            } else {
                ui.add(egui::TextEdit::singleline(&mut addition.draft).desired_width(f32::INFINITY));
                if vats_rule {
                    if let Some(limb) = limb_dropdown(ui, &mut self.limb_filter) { addition.draft = limb; }
                }
            }
            ui.horizontal(|ui| {
                if ui.button(tr!("Add")).clicked() {
                    let value = addition_value(addition.format, &addition.draft);
                    let update = parent.insert(&self.file.text, addition.key.trim(), &value);
                    keep = update.is_err();
                    result = Some(update);
                }
                if ui.button(tr!("Cancel")).clicked() { keep = false; }
            });
        });
        (keep, result)
    }
}

fn addition_value(format: AddFormat, draft: &str) -> String {
    match format {
        AddFormat::Text => Value::from(draft).to_string(),
        AddFormat::Limb => serde_json::json!({
            "partName": draft,
            "notCrippled": false,
            "minHitChance": -1,
            "hasCenterMasochist": null,
            "hasTormentor": null
        })
        .to_string(),
        AddFormat::Value => draft.to_owned(),
        AddFormat::ConditionalLimb => serde_json::json!({
            "partName": draft,
            "notCrippled": false,
            "minHitChance": -1,
            "hasCenterMasochist": null,
            "hasTormentor": null
        })
        .to_string(),
        AddFormat::LimbList => serde_json::json!([draft]).to_string(),
    }
}

fn safe_rule_default(example: Option<&str>) -> String {
    let source = example.and_then(|example| json5::from_str::<Value>(example).ok());
    let mut rule = source
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    rule.insert("enabled".into(), Value::Bool(false));
    rule.insert("testRun".into(), Value::Bool(true));
    rule.insert("name".into(), Value::String(String::new()));
    if !rule.contains_key("itemNames") && !rule.contains_key("subconfigs") {
        rule.insert("itemNames".into(), Value::Array(Vec::new()));
    }
    Value::Object(rule).to_string()
}

fn setting_row(ui: &mut egui::Ui, label: &str, path: &str, controls: impl FnOnce(&mut egui::Ui)) -> bool {
    let width = ui.available_width();
    let draw_label = |ui: &mut egui::Ui| {
        ui.add(egui::Label::new(label).wrap()).on_hover_text(path);
    };
    if width >= 480.0 {
        ui.horizontal_top(|ui| {
            let label_width = (width * 0.3).min(360.0);
            ui.allocate_ui_with_layout(
                egui::vec2(label_width, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(label_width);
                    draw_label(ui);
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let remove = ui.small_button(tr!("Remove")).clicked();
                ui.vertical(controls);
                remove
            })
            .inner
        })
        .inner
    } else {
        draw_label(ui);
        ui.vertical(controls);
        ui.small_button(tr!("Remove")).clicked()
    }
}

fn edit_value(
    ui: &mut egui::Ui,
    value: &Value,
    kind: Option<Kind>,
    choices: Option<&[&str]>,
) -> Option<Value> {
    let choices = choices.or(match kind {
        Some(Kind::Choice(_, options)) => Some(options),
        Some(Kind::Alignment(_)) => Some(&["left", "center", "right"]),
        _ => None,
    });
    if let Some(choices) = choices {
        let mut current = value.as_str().unwrap_or_default();
        let original = current;
        egui::ComboBox::from_id_salt("choice")
            .width(ui.available_width())
            .truncate()
            .selected_text(current)
            .show_ui(ui, |ui| {
                for &option in choices {
                    ui.selectable_value(&mut current, option, option);
                }
            });
        return (original != current).then(|| Value::from(current));
    }
    if matches!(kind, Some(Kind::Recheck)) {
        let states = [
            (Value::Bool(false), tr!("Off")),
            (Value::Bool(true), tr!("On")),
            (Value::from("hasTormentor"), "Tormentor"),
        ];
        let mut current = value.clone();
        let label = states
            .iter()
            .find(|(state, _)| state == value)
            .map_or("", |(_, label)| *label);
        egui::ComboBox::from_id_salt("recheck")
            .width(ui.available_width())
            .truncate()
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (state, label) in states {
                    ui.selectable_value(&mut current, state, label);
                }
            });
        return (current != *value).then_some(current);
    }
    if matches!(kind, Some(Kind::PerkCondition)) {
        let original = value.as_bool();
        let mut selected = original;
        let states = [
            (None, tr!("Any")),
            (Some(true), tr!("Equipped")),
            (Some(false), tr!("Not equipped")),
        ];
        egui::ComboBox::from_id_salt("perk")
            .width(ui.available_width())
            .truncate()
            .selected_text(states.iter().find(|(state, _)| *state == selected)?.1)
            .show_ui(ui, |ui| {
                for (state, label) in states {
                    ui.selectable_value(&mut selected, state, label);
                }
            });
        return (selected != original).then(|| selected.map_or(Value::Null, Value::Bool));
    }
    match value {
        Value::Bool(value) => {
            let mut checked = *value;
            ui.checkbox(&mut checked, "")
                .changed()
                .then_some(Value::Bool(checked))
        }
        Value::String(value) => {
            let mut draft = value.clone();
            let editor = if draft.contains(['\n', '\r']) {
                egui::TextEdit::multiline(&mut draft)
            } else {
                egui::TextEdit::singleline(&mut draft)
            };
            ui.add(editor.desired_width(f32::INFINITY))
                .changed()
                .then(|| Value::from(draft))
        }
        Value::Number(value) => match kind {
            Some(Kind::Integer(_, min, max)) => {
                let mut current = value.as_i64()?;
                let changed = if max.saturating_sub(min) <= 1000 {
                    ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(0.0);
                    ui.add(egui::Slider::new(&mut current, min..=max)).changed()
                } else {
                    ui.add(egui::DragValue::new(&mut current).range(min..=max))
                        .changed()
                };
                changed.then(|| Value::from(current))
            }
            Some(Kind::Number(_, min, max)) => {
                let mut current = value.as_f64()?;
                let changed = if max - min <= 1500.0 {
                    ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(0.0);
                    ui.add(egui::Slider::new(&mut current, min..=max)).changed()
                } else {
                    ui.add(egui::DragValue::new(&mut current).range(min..=max))
                        .changed()
                };
                changed.then(|| Value::from(current))
            }
            _ => {
                if let Some(mut current) = value.as_i64() {
                    ui.add(egui::DragValue::new(&mut current))
                        .changed()
                        .then(|| Value::from(current))
                } else {
                    let mut current = value.as_f64()?;
                    ui.add(egui::DragValue::new(&mut current))
                        .changed()
                        .then(|| Value::from(current))
                }
            }
        },
        _ => {
            ui.weak("null");
            None
        }
    }
}

fn vats_rule_summary(node: &Node) -> Option<String> {
    let (name, conditions) = match &node.value {
        NodeValue::Scalar(value) => (value.as_str()?, &[][..]),
        NodeValue::Collection {
            array: false,
            entries,
            ..
        } => {
            let field = entries
                .iter()
                .find(|entry| entry.key.as_deref() == Some("partName"));
            let name = match field.map(|entry| &entry.node.value) {
                Some(NodeValue::Scalar(value)) => value.as_str()?,
                Some(_) => return None,
                None => "",
            };
            (name, entries.as_slice())
        }
        _ => return None,
    };
    let name = if name.is_empty() {
        tr!("Any limb")
    } else {
        name
    };
    let details: Vec<_> = conditions
        .iter()
        .filter_map(|entry| {
            let key = entry.key.as_deref()?;
            if key == "partName" {
                return None;
            }
            let NodeValue::Scalar(value) = &entry.node.value else {
                return None;
            };
            let detail = match (key, value) {
                ("minHitChance", Value::Number(number))
                    if number.as_f64().is_some_and(|chance| chance < 0.0) =>
                {
                    tr!("No hit minimum").into()
                }
                ("minHitChance", Value::Number(number)) => {
                    tr!("{chance}% min hit", chance = number)
                }
                ("notCrippled", Value::Bool(true)) => tr!("Skip crippled limbs").into(),
                ("notCrippled", Value::Bool(false)) => tr!("Allow crippled limbs").into(),
                ("hasCenterMasochist" | "hasTormentor", value)
                    if value.is_boolean() || value.is_null() =>
                {
                    let perk = if key == "hasCenterMasochist" {
                        "Center Masochist"
                    } else {
                        "Tormentor"
                    };
                    let condition = match value.as_bool() {
                        Some(true) => tr!("Equipped"),
                        Some(false) => tr!("Not equipped"),
                        None => tr!("Any"),
                    };
                    format!("{perk}: {condition}")
                }
                _ => format!("{key}={value}"),
            };
            Some(detail)
        })
        .collect();
    Some(if details.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({})", details.join(", "))
    })
}

fn limb_dropdown(ui: &mut egui::Ui, filter: &mut String) -> Option<String> {
    let mut chosen = None;
    ui.menu_button(tr!("Choose limb"), |ui| {
        ui.add(
            egui::TextEdit::singleline(filter).hint_text(tr!("Filter by creature, FormID or limb")),
        );
        let query = filter.to_lowercase();
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                let mut seen = std::collections::HashSet::new();
                for (id, creature, limb, damage, health) in in_game::limbs() {
                    if !limb.to_lowercase().contains(&query)
                        && !creature.to_lowercase().contains(&query)
                        && !id.to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    if !seen.insert(limb.to_lowercase()) {
                        continue;
                    }
                    if ui
                        .button(limb)
                        .on_hover_text(format!(
                            "{creature} ({id}) · DMG ×{damage} · Health {health}%"
                        ))
                        .clicked()
                    {
                        chosen = Some(limb.to_owned());
                        ui.close();
                    }
                }
            });
    });
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_fields_expand_on_wide_windows_and_stack_on_narrow_windows() {
        for width in [360.0, 1100.0] {
            let ctx = egui::Context::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 240.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let page = ui.available_rect_before_wrap();
                    let mut target = String::from("BACK PANEL");
                    setting_row(ui, "Target limb", "priorities / partName", |ui| {
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut target).desired_width(f32::INFINITY),
                        ).rect;
                        assert!(field.right() <= page.right() + 1.0);
                        if width > 480.0 {
                            assert!(field.left() > page.left() + width * 0.25);
                            assert!(field.width() > width * 0.5);
                        } else {
                            assert!(field.left() < page.left() + 8.0);
                            assert!(field.width() > width * 0.9);
                            assert!(field.top() > page.top() + 12.0);
                        }
                    });
                },
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn adding_a_vats_limb_creates_a_structured_rule() {
        let text = r#"{ priorities: { "STORM GOLIATH": [] } }"#;
        let root = in_game::document(text).unwrap();
        let rules = root
            .at(&["priorities".into(), "STORM GOLIATH".into()])
            .unwrap();
        let value = addition_value(AddFormat::Limb, "HEAD");
        let updated = rules.insert(text, "", &value).unwrap();
        let parsed = json5::from_str::<Value>(&updated).unwrap();
        assert_eq!(
            parsed["priorities"]["STORM GOLIATH"][0]["partName"],
            "HEAD"
        );
        assert!(parsed["priorities"]["STORM GOLIATH"][0].is_object());
        assert_eq!(
            parsed["priorities"]["STORM GOLIATH"][0],
            serde_json::json!({
                "partName": "HEAD",
                "notCrippled": false,
                "minHitChance": -1,
                "hasCenterMasochist": null,
                "hasTormentor": null
            })
        );
    }

    #[test]
    fn vats_rule_labels_use_the_target_names_and_keep_rule_order() {
        let doc = in_game::document(r#"{priorities: {"STORM GOLIATH": [
            {partName: "GLASS", minHitChance: 1, hasCenterMasochist: true}, "BACK PANEL", {partName: "LEFT ARM", notCrippled: true, hasTormentor: false}, {minHitChance: 80}, {partName: "", notCrippled: false, minHitChance: -1}
        ]}}"#).unwrap();
        let creature = doc
            .at(&["priorities".into(), "STORM GOLIATH".into()])
            .unwrap();
        let NodeValue::Collection { entries, .. } = &creature.value else {
            panic!("expected a rule list")
        };
        let labels: Vec<_> = entries
            .iter()
            .filter_map(|entry| vats_rule_summary(&entry.node))
            .collect();
        assert_eq!(
            labels,
            [
                "GLASS (1% min hit, Center Masochist: Equipped)",
                "BACK PANEL",
                "LEFT ARM (Skip crippled limbs, Tormentor: Not equipped)",
                "Any limb (80% min hit)",
                "Any limb (Allow crippled limbs, No hit minimum)"
            ]
        );
    }
}
