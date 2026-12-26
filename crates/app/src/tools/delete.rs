//! Deletes the object.

use eframe::egui::Key;
use scad_syntax::edit::remove_statement;

use super::{Change, Follow, Group, Icon, Target, Tool};

pub struct Delete;

impl Tool for Delete {
    fn label(&self) -> &'static str {
        "Delete"
    }

    fn icon(&self) -> Icon {
        Icon::Trash
    }

    fn group(&self) -> Group {
        Group::Modify
    }

    fn hint(&self) -> &'static str {
        "Delete the object and its code"
    }

    fn key(&self) -> Option<Key> {
        Some(Key::Delete)
    }

    fn runs_at_once(&self) -> bool {
        true
    }

    fn edit(&self, target: &Target<'_>, text: &str) -> Result<Change, String> {
        let object = target.object()?;
        Ok(Change {
            edits: remove_statement(text, object.statement).map_err(|err| err.to_string())?,
            follow: Follow::Nothing,
            copies: object.copy_count(),
            done: format!("Deleted {}", object.summary),
        })
    }
}
