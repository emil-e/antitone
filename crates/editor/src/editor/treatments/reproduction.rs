use super::*;
use crate::{
    colour_treatments::{frontier, monochrome, reproduction::Selection, spektrafilm},
    project::Reproduction,
};

impl Editor {
    pub(in crate::editor) fn unavailable_reproduction(&self) -> Option<String> {
        let record = self.document.project.rendering.reproduction.as_ref()?;
        if let Err(error) = record.resolve() {
            return Some(error.to_string());
        }
        self.source_services
            .as_ref()?
            .display
            .reproduction_error(record)
    }

    pub(in crate::editor) fn select_reproduction(&mut self, selection: Option<Selection>) {
        if !self.treatment_request_allowed() || self.dialogs.is_open() {
            return;
        }
        let result = self.edit_project("Reproduction").and_then(|mut edit| {
            edit.update(|project| {
                project.rendering.reproduction = selection.map(Selection::record)
            });
            self.commit_project(edit)
        });
        if let Err(error) = result {
            self.treatment_failed(error.to_string());
        }
    }

    pub(super) fn reproduction_controls(&mut self, ui: &mut egui::Ui) {
        let current = self.document.project.rendering.reproduction.as_ref();
        let summary = match current {
            None => "None".into(),
            Some(record) => record
                .resolve()
                .map_or_else(|_| "Unavailable".into(), Selection::name),
        };

        let mut next = None;
        let mut clear = false;
        ui.add_enabled_ui(self.treatment_request_allowed(), |ui| {
            let (_, action) = ui::section(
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
                |ui| {
                    if let Some(reason) = self.unavailable_reproduction() {
                        ui::ContextualStatus::new(ui::StatusLevel::Warning, reason).compact(ui);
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
                },
            );
            clear |= action.reset;
        });

        if clear {
            self.select_reproduction(None);
        } else if let Some(selection) = next {
            self.select_reproduction(Some(selection));
        }
    }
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
            let paper_changed = choose_medium(ui, "Paper", &mut medium, Paper::all(), Paper::name);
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
