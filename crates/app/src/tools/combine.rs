//! Combines two objects: union, difference, intersection.

use eframe::egui;
use scad_syntax::edit::{BooleanOp, combine_statements};

use super::{Change, Follow, Group, Icon, Target, Tool, look};

pub struct Combine {
    op: BooleanOp,
    /// The object selected second comes first.
    swapped: bool,
}

impl Default for Combine {
    fn default() -> Self {
        Self {
            op: BooleanOp::Union,
            swapped: false,
        }
    }
}

impl Tool for Combine {
    fn label(&self) -> &'static str {
        "Combine"
    }

    fn icon(&self) -> Icon {
        Icon::Combine
    }

    fn group(&self) -> Group {
        Group::Modify
    }

    fn hint(&self) -> &'static str {
        "Join two objects, subtract one from the other, or keep what they have in common"
    }

    fn ends_when_done(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.swapped = false;
    }

    fn panel(&mut self, ui: &mut egui::Ui, target: &Target<'_>) -> bool {
        let (mut first, mut second) = match (target.object(), target.second()) {
            (Ok(first), Ok(second)) => (first, second),
            (_, Err(reason)) | (Err(reason), _) => {
                ui.weak(reason);
                return false;
            }
        };
        if self.swapped {
            std::mem::swap(&mut first, &mut second);
        }
        for (name, object) in [("First", first), ("Second", second)] {
            ui.horizontal(|ui| {
                ui.label(name);
                let code = egui::RichText::new(&object.summary).monospace();
                ui.add(egui::Label::new(code).truncate());
            });
        }
        if ui.small_button("Swap").clicked() {
            self.swapped = !self.swapped;
        }
        ui.add_space(4.0);
        let mut apply = false;
        for (op, icon, label, hint) in [
            (
                BooleanOp::Union,
                Icon::Union,
                "Union",
                "Join them in one object",
            ),
            (
                BooleanOp::Difference,
                Icon::Difference,
                "Difference",
                "Subtract the second from the first, to make a hole",
            ),
            (
                BooleanOp::Intersection,
                Icon::Intersection,
                "Intersection",
                "Keep only the part they have in common",
            ),
        ] {
            if look::button(ui, icon, label, false)
                .on_hover_text(hint)
                .clicked()
            {
                self.op = op;
                apply = true;
            }
        }
        apply
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let (first, second) = (target.object()?, target.second()?);
        let mut statements = [first.statement, second.statement];
        if self.swapped {
            statements.reverse();
        }
        let edits = combine_statements(text, &statements, self.op).map_err(|err| {
            format!("{err}. Choose two objects written next to each other in the code.")
        })?;
        // The result is written around the one that comes first in the text.
        let anchor = if first.statement.start() < second.statement.start() {
            first.statement
        } else {
            second.statement
        };
        Ok(Change {
            edits,
            follow: Follow::Around(anchor),
            copies: first.copy_count().max(second.copy_count()),
            done: format!("Combined {} and {}", first.summary, second.summary),
        })
    }
}

#[cfg(test)]
impl Combine {
    pub fn with(op: BooleanOp, swapped: bool) -> Self {
        Self { op, swapped }
    }
}
