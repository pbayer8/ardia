use std::sync::Arc;

use serde_json::{Map, Value};

use super::Tx;
use super::changes::Topics;
use crate::groups::{FolderLook, GroupColor};
use crate::ids::BookmarkId;
use crate::state::BrowserState;

const FOLDER_LOOKS: &str = "folderLooks";

impl BrowserState {
    pub fn folder_look(&self, folder: &BookmarkId) -> Option<FolderLook> {
        let row = self
            .persisted
            .extra
            .get(FOLDER_LOOKS)?
            .as_object()?
            .get(folder.as_str())?
            .as_object()?;
        FolderLook::new(
            row.get("icon").and_then(Value::as_str).map(str::to_owned),
            row.get("color")
                .and_then(Value::as_str)
                .and_then(GroupColor::from_key),
        )
    }
}

impl Tx<'_> {
    pub(super) fn remember_folder_looks(&mut self, looks: Vec<(BookmarkId, FolderLook)>) {
        if looks.is_empty() {
            return;
        }
        let extra = &mut Arc::make_mut(&mut self.s.persisted).extra;
        let table = extra
            .entry(FOLDER_LOOKS.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !table.is_object() {
            *table = Value::Object(Map::new());
        }
        let Some(table) = table.as_object_mut() else {
            return;
        };
        for (folder, look) in looks {
            let mut row = Map::new();
            row.insert("icon".into(), look.icon.map_or(Value::Null, Value::String));
            row.insert(
                "color".into(),
                look.color
                    .map_or(Value::Null, |color| Value::from(color.key())),
            );
            table.insert(folder.as_str().to_owned(), Value::Object(row));
        }
        self.out.changes.note(Topics::BOOKKEEPING, false);
    }
}
