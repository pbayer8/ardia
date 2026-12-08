use std::collections::BTreeSet;

pub const NOT_ON_MAC: &[(&str, &str)] = &[
    (
        "plugins",
        "served only by the legacy manifest 1 and 2 plugin runtime, which is gone; Plugins v3 plugins call Ardia in process (#7479)",
    ),
    (
        "plugins.call",
        "served only by the legacy manifest 1 and 2 plugin runtime, which is gone; Plugins v3 plugins call Ardia in process (#7479)",
    ),
    (
        "plugins.disable",
        "served only by the legacy manifest 1 and 2 plugin runtime, which is gone; Plugins v3 plugins call Ardia in process (#7479)",
    ),
    (
        "plugins.enable",
        "served only by the legacy manifest 1 and 2 plugin runtime, which is gone; Plugins v3 plugins call Ardia in process (#7479)",
    ),
    (
        "plugins.official",
        "served only by the legacy manifest 1 and 2 plugin runtime, which is gone; Plugins v3 plugins call Ardia in process (#7479)",
    ),
    (
        "plugins.remove",
        "served only by the legacy manifest 1 and 2 plugin runtime, which is gone; Plugins v3 plugins call Ardia in process (#7479)",
    ),
];

pub const STILL_TO_PORT: &[&str] = &[];

pub const NEW_ON_MAC: &[(&str, &str)] = &[
    (
        "test.pageWindowDrag",
        "a test-only probe of the page-header window drag's renderer check, which the old app never had (#6830)",
    ),
    (
        "features.status",
        "added after the port: a read-only view of what Settings shows for updates, the ad blocker and Sync's platform copy, for packaged-build checks (#7452)",
    ),
    (
        "sync.addRemoteProfile",
        "added after the port: Settings' Add beside a profile from another device (#4577)",
    ),
    (
        "sync.removeRemoteProfile",
        "added after the port: Settings' Remove… beside a profile from another device (#4577)",
    ),
    (
        "search.sites",
        "added after the port: lists Settings' Site search entries (#4434)",
    ),
    (
        "search.addSite",
        "added after the port: Settings' Site search Add… (#4434)",
    ),
    (
        "search.updateSite",
        "added after the port: editing a Site search entry in Settings (#4434)",
    ),
    (
        "search.removeSite",
        "added after the port: removing a Site search entry in Settings (#4434)",
    ),
    (
        "tabs.setInterceptors",
        "added after the port: deterministic JS dialog, file chooser, download, and permission interception for agent tabs",
    ),
    (
        "tabs.getInterceptors",
        "added after the port: inspect active interceptor policy and captured dialogs/downloads for agent tabs",
    ),
    (
        "tabs.answerDialog",
        "added after the port: answer a queued JS dialog on an intercepted agent tab",
    ),
    (
        "tabs.pageDelta",
        "added after the port: incremental accessibility-tree diffs keyed by snapshotGen",
    ),
    (
        "tabs.networkDelta",
        "added after the port: built-in per-tab network-error and slow-request ring buffer delta",
    ),
    (
        "tabs.act",
        "added after the port: atomic act + settle + observe call for agentic tab control",
    ),
];

const OLD_SOCKET_METHODS: &str = include_str!("old_socket_methods.txt");

pub fn old_methods() -> BTreeSet<String> {
    OLD_SOCKET_METHODS
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub fn port_methods() -> BTreeSet<String> {
    crate::control_protocol::CATALOG
        .iter()
        .map(|spec| spec.name.to_owned())
        .chain(super::table::methods().map(|m| m.name.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_old_socket_method_is_answered_or_listed_with_a_reason() {
        let port = port_methods();
        assert!(
            port.len() > 150,
            "only {} methods answered by the port",
            port.len()
        );
        let skipped: BTreeSet<&str> = NOT_ON_MAC.iter().map(|(name, _)| *name).collect();
        let pending: BTreeSet<&str> = STILL_TO_PORT.iter().copied().collect();
        let done: Vec<&&str> = pending
            .iter()
            .filter(|name| port.contains(**name))
            .collect();
        assert!(
            done.is_empty(),
            "{done:?} are answered now; take them out of STILL_TO_PORT"
        );
        for (name, reason) in NOT_ON_MAC {
            assert!(
                !reason.trim().is_empty(),
                "{name} is skipped without a reason"
            );
            assert!(
                !port.contains(*name),
                "{name} is answered, so it isn't skipped"
            );
        }
        let old = old_methods();
        assert!(
            old.len() > 150,
            "only {} baseline old socket methods loaded",
            old.len()
        );
        let missing: Vec<&String> = old
            .iter()
            .filter(|name| {
                !port.contains(*name)
                    && !skipped.contains(name.as_str())
                    && !pending.contains(name.as_str())
            })
            .collect();
        assert!(
            missing.is_empty(),
            "the port answers unknown_method for {missing:?}"
        );
        let stale: Vec<&&str> = pending
            .iter()
            .chain(skipped.iter())
            .filter(|name| !old.contains(**name))
            .collect();
        assert!(stale.is_empty(), "{stale:?} aren't old socket methods");
    }

    #[test]
    fn every_table_method_is_an_old_socket_method() {
        let old = old_methods();
        let new: BTreeSet<&str> = NEW_ON_MAC.iter().map(|(name, _)| *name).collect();
        let mut seen = BTreeSet::new();
        for method in super::super::table::methods() {
            assert!(
                seen.insert(method.name),
                "duplicate table method {}",
                method.name
            );
            assert!(
                old.contains(method.name) || new.contains(method.name),
                "{} isn't an old socket method; a method new on the Mac goes in NEW_ON_MAC",
                method.name
            );
        }
    }

    #[test]
    fn every_method_new_on_the_mac_is_answered_has_a_reason_and_isnt_an_old_one() {
        let port = port_methods();
        let old = old_methods();
        for (name, reason) in NEW_ON_MAC {
            assert!(
                !reason.trim().is_empty(),
                "{name} is listed without a reason"
            );
            assert!(
                port.contains(*name),
                "{name} isn't answered, so it isn't new on the Mac"
            );
            assert!(
                !old.contains(*name),
                "{name} is an old socket method, so it isn't new"
            );
        }
    }
}
