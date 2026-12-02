//! Access control for Bunny Edge Storage. The hub (or local store when signed out) decides
//! what a session may reach from the calling tab and its `spawned_by` chain.

use super::{join_prefix, normalize_prefix, AccessMode, Offer, OfferedZone, Zone, UNKNOWN_TAB};
use crate::agent::{Role, CAPTAIN_CONNECTOR, DELEGATE_CONNECTOR, EXTERNAL_CONNECTOR_PREFIX, INTERACTIVE_CONNECTOR};
use crate::wire::TabView;

const WALK_MAX: usize = 8;

/// A workflow's explicit Bunny Storage step, from its stored graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub zone: String,
    pub prefix: String,
    pub mode: AccessMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub zones: Vec<Zone>,
    pub active: Zone,
    pub prefix: Option<String>,
    pub mode: AccessMode,
}

impl Grant {
    pub fn offer(&self) -> Offer {
        Offer {
            zones: self
                .zones
                .iter()
                .map(|z| OfferedZone { id: z.id.clone(), region: z.region, pull_url: z.pull_url.clone() })
                .collect(),
            default_zone: self.active.id.clone(),
            prefix: self.prefix.clone(),
            mode: self.mode,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op<'a> {
    Offer,
    List { zone: Option<&'a str>, prefix: Option<&'a str> },
    Upload { zone: Option<&'a str>, remote_path: &'a str },
    Download { zone: Option<&'a str>, remote_path: &'a str },
    Delete { zone: Option<&'a str>, remote_path: &'a str },
}

enum Run {
    ByHand,
    Workflow(String),
}

const PARENT_GONE: &str = "The session that started this one is gone, so pinned cannot tell who it works for. It cannot access Bunny Storage.";
const NOT_CONNECTED: &str = "Bunny Storage is not connected. Connect a Storage Zone under Settings, Connectors, Bunny Storage.";

/// Decides whether the session in `tab` on `machine` may perform `op`, returning the resolved
/// `Grant` (with `active` zone selected) and the effective jailed remote path (empty for `Offer`).
pub fn decide(
    machine: &str,
    tab: &str,
    find: &dyn Fn(&str, &str) -> Option<TabView>,
    zones: &[Zone],
    step: &dyn Fn(&str) -> Option<Option<Step>>,
    op: Op<'_>,
) -> Result<(Grant, String), String> {
    if zones.is_empty() {
        return Err(NOT_CONNECTED.into());
    }
    let calling = find(machine, tab).ok_or(UNKNOWN_TAB)?;
    let run = walk(machine, calling, find, step)?;
    let (allowed_zones, default_zone, prefix, mode) = match run {
        Run::ByHand => (zones.to_vec(), zones[0].clone(), None, AccessMode::Full),
        Run::Workflow(wf_id) => match step(&wf_id).flatten() {
            Some(s) => {
                if s.mode == AccessMode::Off {
                    return Err("This workflow's Bunny Storage step turns Bunny Storage off.".into());
                }
                let picked = if s.zone.trim().is_empty() {
                    zones[0].clone()
                } else {
                    zones
                        .iter()
                        .find(|z| z.id == s.zone)
                        .cloned()
                        .ok_or_else(|| format!("This workflow's Bunny Storage step uses zone `{}`, which is not connected.", s.zone))?
                };
                let prefix = if s.prefix.trim().is_empty() {
                    None
                } else {
                    Some(normalize_prefix(&s.prefix)?)
                };
                (vec![picked.clone()], picked, prefix, s.mode)
            }
            None => (vec![zones[0].clone()], zones[0].clone(), Some(format!("workflows/{wf_id}/")), AccessMode::ReadWrite),
        },
    };

    let requested_zone = match op {
        Op::Offer => None,
        Op::List { zone, .. } | Op::Upload { zone, .. } | Op::Download { zone, .. } | Op::Delete { zone, .. } => {
            zone.map(str::trim).filter(|z| !z.is_empty())
        }
    };
    let active = match requested_zone {
        None => default_zone,
        Some(wanted) => allowed_zones
            .iter()
            .find(|z| z.id == wanted)
            .cloned()
            .ok_or_else(|| format!("Bunny Storage zone `{wanted}` is not available to this session."))?,
    };

    let effective_path = match op {
        Op::Offer => String::new(),
        Op::List { prefix: asked, .. } => {
            if !mode.can_read() {
                return Err("This session does not have read access to Bunny Storage.".into());
            }
            join_prefix(prefix.as_deref(), asked.unwrap_or(""), true)?
        }
        Op::Download { remote_path, .. } => {
            if !mode.can_read() {
                return Err("This session does not have read access to Bunny Storage.".into());
            }
            join_prefix(prefix.as_deref(), remote_path, false)?
        }
        Op::Upload { remote_path, .. } => {
            if !mode.can_write() {
                return Err(format!("This session's Bunny Storage access is `{}`, so uploading is not allowed.", mode.name()));
            }
            join_prefix(prefix.as_deref(), remote_path, false)?
        }
        Op::Delete { remote_path, .. } => {
            if !mode.can_delete() {
                return Err(format!("This session's Bunny Storage access is `{}`, so deleting is not allowed.", mode.name()));
            }
            join_prefix(prefix.as_deref(), remote_path, false)?
        }
    };

    Ok((Grant { zones: allowed_zones, active, prefix, mode }, effective_path))
}

fn walk(
    machine: &str,
    calling: TabView,
    find: &dyn Fn(&str, &str) -> Option<TabView>,
    step: &dyn Fn(&str) -> Option<Option<Step>>,
) -> Result<Run, String> {
    let (mut on, mut tab) = (machine.to_owned(), calling);
    for _ in 0..WALK_MAX {
        if tab.taste_chat {
            return Err("The taste chat does not access Bunny Storage.".into());
        }
        if tab.orchestrator_global {
            return Ok(Run::ByHand);
        }
        match tab.connector.as_deref() {
            Some(id) if step(id).is_some() => return Ok(Run::Workflow(id.to_owned())),
            Some(id) if id.starts_with(EXTERNAL_CONNECTOR_PREFIX) => {
                return Err("An external agent drives this session, so it cannot access Bunny Storage.".into());
            }
            Some(DELEGATE_CONNECTOR) if tab.spawned_by.is_none() => {
                return Err(PARENT_GONE.into());
            }
            Some(INTERACTIVE_CONNECTOR | CAPTAIN_CONNECTOR) if tab.spawned_by.is_none() => {
                return if tab.role == Some(Role::Worker) { Err(PARENT_GONE.into()) } else { Ok(Run::ByHand) };
            }
            Some(INTERACTIVE_CONNECTOR | DELEGATE_CONNECTOR | CAPTAIN_CONNECTOR) | None => {}
            Some(id) => {
                return Err(format!("This session runs under `{id}`, which is no workflow pinned knows, so it cannot access Bunny Storage."));
            }
        }
        let Some(parent) = tab.spawned_by.clone() else {
            return if tab.role == Some(Role::Worker) { Err(PARENT_GONE.into()) } else { Ok(Run::ByHand) };
        };
        on = tab.spawned_on.clone().unwrap_or(on);
        tab = find(&on, &parent).ok_or(PARENT_GONE)?;
    }
    Err(format!("This session sits more than {WALK_MAX} sessions below the one that started the work, so pinned cannot tell who it works for."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bunny::Region;
    use serde_json::json;

    fn zone(id: &str, region: Region) -> Zone {
        Zone { id: id.into(), region, pull_url: Some(format!("https://{id}.b-cdn.net")), key_hint: "…1234".into() }
    }

    fn tab(id: &str) -> TabView {
        serde_json::from_value(json!({
            "id": id,
            "cwd": "/Users/f/site",
            "bypass": false,
            "running": true,
            "status": null,
            "title": null,
            "message": null,
            "resume_at": null,
            "connector": null,
            "opened": 1
        }))
        .unwrap()
    }

    fn with(id: &str, edit: impl FnOnce(&mut TabView)) -> TabView {
        let mut t = tab(id);
        edit(&mut t);
        t
    }

    fn step(id: &str) -> Option<Option<Step>> {
        match id {
            "wf-default" => Some(None),
            "wf-full" => Some(Some(Step { zone: "assets".into(), prefix: "reels/".into(), mode: AccessMode::Full })),
            "wf-ro" => Some(Some(Step { zone: String::new(), prefix: "public/".into(), mode: AccessMode::ReadOnly })),
            "wf-off" => Some(Some(Step { zone: String::new(), prefix: String::new(), mode: AccessMode::Off })),
            "wf-gone" => Some(Some(Step { zone: "removed-zone".into(), prefix: String::new(), mode: AccessMode::ReadWrite })),
            _ => None,
        }
    }

    #[test]
    fn access_matrix_allows_interactive_boxes_orchestrator_and_jails_workflows() {
        let m1 = vec![
            tab("thread"),
            with("global", |t| t.orchestrator_global = true),
            with("captain", |t| t.role = Some(Role::Orchestrator)),
            with("worker", |t| {
                t.role = Some(Role::Worker);
                t.spawned_by = Some("captain".into());
            }),
            with("box-session", |t| t.connector = Some(INTERACTIVE_CONNECTOR.into())),
            with("box-captain", |t| {
                t.connector = Some(CAPTAIN_CONNECTOR.into());
                t.role = Some(Role::Orchestrator);
            }),
            with("wf-default-tab", |t| t.connector = Some("wf-default".into())),
            with("wf-default-worker", |t| {
                t.role = Some(Role::Worker);
                t.spawned_by = Some("wf-default-tab".into());
            }),
            with("wf-full-tab", |t| t.connector = Some("wf-full".into())),
            with("wf-ro-tab", |t| t.connector = Some("wf-ro".into())),
            with("wf-off-tab", |t| t.connector = Some("wf-off".into())),
            with("wf-gone-tab", |t| t.connector = Some("wf-gone".into())),
            with("taste", |t| t.taste_chat = true),
            with("taste-child", |t| t.spawned_by = Some("taste".into())),
            with("external", |t| t.connector = Some("mcp:abc".into())),
            with("orphan-worker", |t| t.role = Some(Role::Worker)),
            with("orphan-delegate-box", |t| t.connector = Some(DELEGATE_CONNECTOR.into())),
            with("unknown-wf", |t| t.connector = Some("ghost-wf".into())),
        ];
        let m2 = vec![with("delegate-box", |t| {
            t.connector = Some(DELEGATE_CONNECTOR.into());
            t.role = Some(Role::Worker);
            t.spawned_by = Some("wf-default-tab".into());
            t.spawned_on = Some("m1".into());
        })];
        let find = |machine: &str, id: &str| match machine {
            "m1" => m1.iter().find(|t| t.id == id).cloned(),
            "m2" => m2.iter().find(|t| t.id == id).cloned(),
            _ => None,
        };
        let zones = [zone("primary", Region::Ny), zone("assets", Region::De)];

        // No zones connected
        assert!(decide("m1", "thread", &find, &[], &step, Op::Offer).is_err());

        // Interactive, Global Orchestrator, Captain, Worker, Upstash Box session & captain -> Full, all zones, no prefix
        for id in ["thread", "global", "captain", "worker", "box-session", "box-captain"] {
            let (grant, path) = decide("m1", id, &find, &zones, &step, Op::Delete { zone: Some("assets"), remote_path: "a/b.mp4" }).unwrap();
            assert_eq!(grant.mode, AccessMode::Full, "{id}");
            assert_eq!(grant.active.id, "assets", "{id}");
            assert_eq!(grant.zones.len(), 2, "{id}");
            assert_eq!(grant.prefix, None, "{id}");
            assert_eq!(path, "a/b.mp4", "{id}");
        }

        // Zero-config workflow default: default zone only, workflows/{id}/ prefix, ReadWrite (delete refused)
        let (grant, path) = decide("m1", "wf-default-tab", &find, &zones, &step, Op::Upload { zone: None, remote_path: "clip.mp4" }).unwrap();
        assert_eq!(grant.active.id, "primary");
        assert_eq!(grant.mode, AccessMode::ReadWrite);
        assert_eq!(grant.prefix.as_deref(), Some("workflows/wf-default/"));
        assert_eq!(path, "workflows/wf-default/clip.mp4");
        assert!(decide("m1", "wf-default-tab", &find, &zones, &step, Op::Delete { zone: None, remote_path: "clip.mp4" }).is_err());
        assert!(decide("m1", "wf-default-tab", &find, &zones, &step, Op::List { zone: Some("assets"), prefix: None }).is_err());

        // Worker and cross-machine delegate box inherit workflow jail
        let (grant, path) = decide("m1", "wf-default-worker", &find, &zones, &step, Op::Upload { zone: None, remote_path: "out.png" }).unwrap();
        assert_eq!(grant.prefix.as_deref(), Some("workflows/wf-default/"));
        assert_eq!(path, "workflows/wf-default/out.png");
        let (grant, path) = decide("m2", "delegate-box", &find, &zones, &step, Op::List { zone: None, prefix: None }).unwrap();
        assert_eq!(grant.prefix.as_deref(), Some("workflows/wf-default/"));
        assert_eq!(path, "workflows/wf-default/");

        // Explicit workflow steps: Full, ReadOnly, Off, disconnected zone
        let (grant, path) = decide("m1", "wf-full-tab", &find, &zones, &step, Op::Delete { zone: None, remote_path: "ep1.mp4" }).unwrap();
        assert_eq!(grant.active.id, "assets");
        assert_eq!(path, "reels/ep1.mp4");

        let (grant, path) = decide("m1", "wf-ro-tab", &find, &zones, &step, Op::Download { zone: None, remote_path: "doc.pdf" }).unwrap();
        assert_eq!(grant.active.id, "primary");
        assert_eq!(path, "public/doc.pdf");
        assert!(decide("m1", "wf-ro-tab", &find, &zones, &step, Op::Upload { zone: None, remote_path: "doc.pdf" }).is_err());

        assert!(decide("m1", "wf-off-tab", &find, &zones, &step, Op::Offer).is_err());
        assert!(decide("m1", "wf-gone-tab", &find, &zones, &step, Op::Offer).is_err());

        // Denied actors: taste chat, taste child, external mcp:*, orphan worker, orphan delegate box, unknown workflow, unknown tab
        for id in ["taste", "taste-child", "external", "orphan-worker", "orphan-delegate-box", "unknown-wf"] {
            assert!(decide("m1", id, &find, &zones, &step, Op::Offer).is_err(), "{id} should be denied");
        }
        assert_eq!(decide("m1", "missing", &find, &zones, &step, Op::Offer).unwrap_err(), UNKNOWN_TAB);
    }
}
