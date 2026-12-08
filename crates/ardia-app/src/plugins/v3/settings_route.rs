use std::sync::Arc;

use ardia_ui::host::{LinkedProgram, PluginDetail};
use ardia_ui::plugins::disclosure::AccessToggle;
use ardia_ui::plugins::model::{PluginPrograms, PluginRemoval, RemovalIdentity};

use super::Manager;

pub struct Route<'a> {
    pub v3: Option<&'a Arc<Manager>>,
}

impl Route<'_> {
    fn owner(&self, name: &str) -> Option<&Arc<Manager>> {
        self.v3.filter(|manager| manager.owns_official(name))
    }

    pub fn detail(&self, name: &str) -> Option<PluginDetail> {
        self.owner(name)?.official_detail(name)
    }

    pub fn removal_identity(&self, name: &str) -> Option<RemovalIdentity> {
        self.owner(name)?.removal_identity(name)
    }

    pub fn remove(&self, name: &str, confirmed: &RemovalIdentity) -> PluginRemoval {
        self.owner(name)
            .map(|manager| manager.remove_confirmed_official(name, confirmed))
            .unwrap_or_default()
    }

    pub fn linked_programs(&self, name: &str) -> Vec<LinkedProgram> {
        self.owner(name)
            .map(|manager| manager.linked_programs(name))
            .unwrap_or_default()
    }

    pub fn turn_off(&self, name: &str) {
        if let Some(manager) = self.owner(name) {
            manager.set_toggle(name, AccessToggle::Enabled, false, "");
        }
    }

    pub fn turn_on(&self, name: &str) {
        if let Some(manager) = self.owner(name) {
            manager.turn_on_approved(name);
        }
    }

    pub fn plugin_programs(&self) -> Vec<PluginPrograms> {
        let mut programs = self
            .v3
            .map(|manager| manager.plugin_programs())
            .unwrap_or_default();
        programs.sort_by(|left, right| left.plugin.cmp(&right.plugin));
        programs
    }

    pub fn relink_programs(&self, name: &str) -> Result<(), String> {
        match self.v3.filter(|manager| {
            manager.owns_official(name) || manager.programs().state(name).is_some()
        }) {
            Some(manager) => manager.relink_programs(name),
            None => Err("This plugin has no programs.".to_owned()),
        }
    }
}
