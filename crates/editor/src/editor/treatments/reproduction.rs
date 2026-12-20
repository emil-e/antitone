use super::*;
use crate::colour_treatments::{
    frontier, monochrome,
    reproduction::{Reproduction, Selection},
    spektrafilm,
};

impl Editor {
    pub(in crate::editor) fn select_reproduction(&mut self, selection: Option<Selection>) {
        if !self.treatment_request_allowed() || self.dialogs.is_open() {
            return;
        }
        let result = self.edit_project("Reproduction").and_then(|mut edit| {
            edit.update(|project| {
                project.rendering.reproduction = selection.map(Selection::record)
            })?;
            self.commit_project(edit)
        });
        if let Err(error) = result {
            self.treatment_failed(error.to_string());
        }
    }

    pub(super) fn reproduction_controls(&mut self, ui: &mut egui::Ui) {
        let project = self.document.project_snapshot();
        let current = project.rendering.reproduction.as_ref();
        let resolved = current.map(Reproduction::resolve);
        let summary = match &resolved {
            None => String::new(),
            Some(Ok(selection)) => selection.name(),
            Some(Err(_)) => "Unavailable".into(),
        };

        let mut next = None;
        let mut clear = false;
        let mut contrast = None;
        ui.add_enabled_ui(self.treatment_request_allowed(), |ui| {
            let (_, action) = ui::section_mixed(
                ui,
                "reproduction",
                "Reproduction",
                ui::SectionHeader {
                    summary: &summary,
                    changed: current.is_some(),
                    reset: Some(current.is_some()),
                    tool: None,
                    default_open: Some(true),
                },
                ui::SectionLead::Following,
                |body| {
                    body.controls(|ui| {
                        if let Some(crate::rendering::preview::DisplayIssue::Reproduction(error)) =
                            self.project_display_issue()
                        {
                            ui::ContextualStatus::new(ui::StatusLevel::Warning, error.to_string())
                                .compact(ui);
                        }
                        let process = current.map(Process::of);
                        if let Some(choice) = dropdown(
                            ui,
                            "Process",
                            Some(process),
                            [
                                None,
                                Some(Process::ColourPrint),
                                Some(Process::BlackAndWhitePrint),
                                Some(Process::Frontier),
                            ]
                            .into_iter(),
                            |choice| choice.map_or("None", Process::name),
                        ) {
                            clear = choice.is_none();
                            next = choice.map(|choice| choice.start(current));
                        }
                        if let Some(record) = current {
                            next = parameters(ui, record).or(next);
                        }
                    });
                    if let Some(Ok(Selection::BlackAndWhitePrint(print))) = resolved {
                        contrast = Some(body.parameters(|ui| contrast_filter(ui, print)));
                    }
                },
            );
            clear |= action.reset;
        });

        if clear {
            self.select_reproduction(None);
        } else if let Some(selection) = next {
            self.select_reproduction(Some(selection));
        } else if let Some((response, print)) = contrast
            && let Some(mut edit) = self.begin_control(
                response,
                crate::editor::editing::ControlScope::Project("Contrast filter"),
            )
        {
            match edit.update(|project| {
                project.rendering.reproduction =
                    Some(Selection::BlackAndWhitePrint(print).record());
            }) {
                Ok(()) => self.commit_control(edit, response),
                Err(error) => self.status.set(format!("Edit rejected: {error}")),
            }
        }
    }
}

fn contrast_filter(
    ui: &mut egui::Ui,
    mut print: monochrome::Selection,
) -> (ui::ControlResponse, monochrome::Selection) {
    let responses: Vec<_> = print.paper.responses().collect();
    let names: Vec<_> = responses.iter().map(|paper| paper.filter()).collect();
    let position = |paper| responses.iter().position(|&p| p == paper).unwrap() as f64;
    let mut value = position(print.paper);
    let help = format!(
        "Paper contrast: {} is softest; {} is hardest.",
        names[0],
        names.last().unwrap()
    );
    let response = ui::ParameterRow::choices(
        ("paper-filter", print.paper.default_response().id()),
        "Filter",
        &names,
    )
    .default_value(position(print.paper.default_response()))
    .help(&help)
    .slider_help(&help)
    .show(ui, &mut value);
    print.paper = responses[value.round() as usize];
    (response.edit, print)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Process {
    ColourPrint,
    BlackAndWhitePrint,
    Frontier,
}

impl Process {
    fn of(record: &Reproduction) -> Self {
        match record {
            Reproduction::ColourPrint { .. } => Self::ColourPrint,
            Reproduction::BlackAndWhitePrint { .. } => Self::BlackAndWhitePrint,
            Reproduction::Frontier { .. } => Self::Frontier,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::ColourPrint => "Colour print",
            Self::BlackAndWhitePrint => "Black & white print",
            Self::Frontier => "Frontier",
        }
    }

    fn start(self, previous: Option<&Reproduction>) -> Selection {
        let negative = match previous {
            Some(
                Reproduction::ColourPrint { negative, .. }
                | Reproduction::Frontier { negative, .. },
            ) => negative.as_deref().and_then(spektrafilm::Negative::from_id),
            _ => None,
        };
        match self {
            Self::ColourPrint => Selection::ColourPrint(spektrafilm::Selection {
                negative,
                paper: Default::default(),
            }),
            Self::BlackAndWhitePrint => {
                Selection::BlackAndWhitePrint(monochrome::Paper::default().into())
            }
            Self::Frontier => Selection::Frontier(frontier::Selection {
                negative,
                variant: frontier::Variant::Standard,
            }),
        }
    }
}

// Resolve fields separately so a retired paper or variant doesn't hide a usable stock.
fn parameters(ui: &mut egui::Ui, record: &Reproduction) -> Option<Selection> {
    match record {
        Reproduction::ColourPrint { negative, paper } => {
            use spektrafilm::{Negative, Paper};
            let mut stock = negative.as_deref().and_then(Negative::from_id);
            let mut medium = Paper::from_id(paper);
            let stock_changed = choose_stock(
                ui,
                &mut stock,
                negative.is_some(),
                Negative::all(),
                Negative::name,
            );
            let paper_changed = choose_medium(ui, "Paper", &mut medium, Paper::all(), Paper::name);
            (stock_changed || paper_changed).then(|| {
                Selection::ColourPrint(spektrafilm::Selection {
                    negative: stock,
                    paper: medium.unwrap_or_default(),
                })
            })
        }
        Reproduction::BlackAndWhitePrint { negative, paper } => {
            use monochrome::{Negative, Paper};
            let mut stock = negative.as_deref().and_then(Negative::from_id);
            let mut medium = Paper::from_id(paper);
            let stock_changed = choose_stock(
                ui,
                &mut stock,
                negative.is_some(),
                Negative::all(),
                Negative::name,
            );
            // Match the grade, not its slider position. Ilford 00 falls back
            // to the softest Foma response only on a deliberate paper change.
            let papers = Paper::media().map(|paper| {
                let Some(current) = medium else { return paper };
                paper
                    .with_filter(current.filter())
                    .unwrap_or_else(|| paper.responses().next().expect("nonempty paper family"))
            });
            let selected = dropdown(ui, "Paper", medium, papers, Paper::medium_name);
            let paper_changed = selected.is_some();
            medium = selected.or(medium);
            (stock_changed || paper_changed).then(|| {
                Selection::BlackAndWhitePrint(monochrome::Selection {
                    negative: stock,
                    paper: medium.unwrap_or_default(),
                })
            })
        }
        Reproduction::Frontier { negative, variant } => {
            use frontier::Variant;
            use spektrafilm::Negative;
            let mut stock = negative.as_deref().and_then(Negative::from_id);
            let mut response = Variant::from_id(variant);
            let stock_changed = choose_stock(
                ui,
                &mut stock,
                negative.is_some(),
                Negative::all(),
                Negative::name,
            );
            let variant_changed =
                choose_medium(ui, "Variant", &mut response, Variant::all(), Variant::name);
            (stock_changed || variant_changed).then(|| {
                Selection::Frontier(frontier::Selection {
                    negative: stock,
                    variant: response.unwrap_or(Variant::Standard),
                })
            })
        }
    }
}

fn choose_stock<T: Copy + Eq>(
    ui: &mut egui::Ui,
    selected: &mut Option<T>,
    recorded: bool,
    stocks: impl Iterator<Item = T>,
    name: fn(T) -> &'static str,
) -> bool {
    let choices = std::iter::once(None).chain(stocks.map(Some));
    let current = (!recorded || selected.is_some()).then_some(*selected);
    if let Some(choice) = dropdown(ui, "Simulated negative", current, choices, |stock| {
        stock.map_or("None", name)
    }) {
        *selected = choice;
        true
    } else {
        false
    }
}

fn choose_medium<T: Copy + Eq>(
    ui: &mut egui::Ui,
    label: &str,
    selected: &mut Option<T>,
    choices: impl Iterator<Item = T>,
    name: fn(T) -> &'static str,
) -> bool {
    if let Some(choice) = dropdown(ui, label, *selected, choices, name) {
        *selected = Some(choice);
        true
    } else {
        false
    }
}

fn dropdown<T: Copy + Eq>(
    ui: &mut egui::Ui,
    label: &str,
    selected: Option<T>,
    choices: impl Iterator<Item = T>,
    name: impl Fn(T) -> &'static str,
) -> Option<T> {
    let mut next = None;
    ui::labelled_inspector_dropdown(
        ui,
        label,
        label,
        selected.map_or("Unavailable", &name),
        |ui| {
            for choice in choices {
                let active = Some(choice) == selected;
                if ui.selectable_label(active, name(choice)).clicked() {
                    if !active {
                        next = Some(choice);
                    }
                    ui.close();
                }
            }
        },
    );
    next
}
