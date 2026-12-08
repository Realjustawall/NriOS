use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};

use nrios_core::package::Target;
use serde::Deserialize;

use crate::{
    build::Spec,
    device::{App, Client},
    project::{Dependency, Project, validate_dependencies},
};

const MAX_BYTES: u64 = 32 * 1024;
const MAX_PEERS: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    id: u32,
    version: u32,
    architecture: u16,
    // Required even when empty: no declaration is not evidence of no dependencies.
    dependencies: Vec<Dependency>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u8,
    peers: Vec<Peer>,
}

#[derive(Debug)]
struct Step {
    requirement: Dependency,
    version: u32,
}

#[derive(Debug)]
pub struct Plan {
    target: Target,
    root_id: u32,
    steps: Vec<Step>,
}

impl Plan {
    pub fn lines(&self, inventory: Option<&[App]>) -> Vec<String> {
        let mut lines = vec![format!(
            "App {} on {} · read-only dependency preflight",
            self.root_id,
            self.target.label()
        )];
        if self.steps.is_empty() {
            lines.push("The saved project declares no dependencies.".into());
        } else {
            for step in &self.steps {
                let requirement = &step.requirement;
                let id = requirement.id;
                let state = match inventory {
                    Some(apps) => {
                        let mut matches = apps.iter().filter(|app| app.id == id);
                        match (matches.next(), matches.next()) {
                            (None, _) => "not installed".into(),
                            (Some(_), Some(_)) => "ambiguous installed ID".into(),
                            (Some(app), None) if app.version == step.version => {
                                "installed revision matches catalog metadata".into()
                            }
                            (Some(app), None) if requirement.accepts(app.version) => format!(
                                "installed v{} is in range, but its dependency metadata is unknown",
                                app.version
                            ),
                            (Some(app), None) => {
                                format!("installed v{} is out of range", app.version)
                            }
                        }
                    }
                    None => "installed revision not read".into(),
                };
                lines.push(format!(
                    "{} · catalog v{} · {state}",
                    requirement.requirement(),
                    step.version
                ));
            }
        }
        lines.push("Catalog declarations are user-supplied. The device does not attest to them or enforce this plan.".into());
        lines
    }
}

pub fn read_plan(project: &Project, target: Target, catalog: &Path) -> Result<Plan, String> {
    if !catalog.is_file() {
        return Err("Select a regular local dependency catalog JSON file".into());
    }
    let mut bytes = Vec::new();
    File::open(catalog)
        .map_err(|error| error.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Dependency catalog exceeds 32 KiB".into());
    }
    let catalog: Catalog = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid dependency catalog: {error}"))?;
    resolve(&project.spec(target), project.dependencies(), catalog)
}

pub fn inventory(client: &mut Client, target: Target) -> Result<Vec<App>, String> {
    let info = client.info()?;
    if info.target() != Some(target) {
        return Err(format!(
            "Connected device does not match {}",
            target.label()
        ));
    }
    if info.slots == 0 {
        return Err("Connected device does not report installed app storage".into());
    }
    client.apps()
}

fn resolve(root: &Spec, dependencies: &[Dependency], catalog: Catalog) -> Result<Plan, String> {
    if catalog.schema != 1 || catalog.peers.len() > MAX_PEERS {
        return Err("Use dependency catalog schema 1 with at most 32 peers".into());
    }
    if root.id == 0 || root.version == 0 {
        return Err("Root project ID and version must be nonzero".into());
    }
    validate_dependencies(root.id, dependencies)?;
    let mut peers = BTreeMap::new();
    for peer in &catalog.peers {
        if peer.id == 0 || peer.id == root.id || peer.version == 0 {
            return Err(format!(
                "Invalid peer ID or version for catalog ID {}",
                peer.id
            ));
        }
        if Target::from_architecture(peer.architecture).is_none() {
            return Err(format!("Unknown architecture for catalog ID {}", peer.id));
        }
        validate_dependencies(peer.id, &peer.dependencies)
            .map_err(|error| format!("Catalog ID {}: {error}", peer.id))?;
        if peers.insert(peer.id, peer).is_some() {
            return Err(format!(
                "Ambiguous catalog: multiple declarations for ID {}",
                peer.id
            ));
        }
    }
    let mut graph = Graph {
        peers,
        active: vec![root.id],
        done: BTreeSet::new(),
        order: Vec::new(),
        ranges: BTreeMap::new(),
        expected_arch: root.target.architecture(),
    };
    graph.visit(dependencies)?;
    let steps = graph
        .order
        .into_iter()
        .map(|id| {
            let requirement = &graph.ranges[&id];
            let peer = graph.peers[&id];
            if !requirement.accepts(peer.version) {
                return Err(format!(
                    "{} · catalog v{} is out of range",
                    requirement.requirement(),
                    peer.version
                ));
            }
            Ok(Step {
                requirement: requirement.clone(),
                version: peer.version,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Plan {
        target: root.target,
        root_id: root.id,
        steps,
    })
}

struct Graph<'a> {
    peers: BTreeMap<u32, &'a Peer>,
    active: Vec<u32>,
    done: BTreeSet<u32>,
    order: Vec<u32>,
    ranges: BTreeMap<u32, Dependency>,
    expected_arch: u16,
}

impl Graph<'_> {
    fn visit(&mut self, dependencies: &[Dependency]) -> Result<(), String> {
        let mut edges = dependencies.iter().collect::<Vec<_>>();
        edges.sort_unstable_by_key(|edge| edge.id);
        for edge in edges {
            if let Some(start) = self.active.iter().position(|&id| id == edge.id) {
                let chain = self.active[start..]
                    .iter()
                    .copied()
                    .chain([edge.id])
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(" → ");
                return Err(format!("Dependency cycle: {chain}"));
            }
            let requiring = self.active.last().copied().unwrap();
            let combined = self.ranges.entry(edge.id).or_insert_with(|| edge.clone());
            combined.min_version = combined.min_version.max(edge.min_version);
            combined.max_version = match (combined.max_version, edge.max_version) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(maximum) = combined.max_version
                && combined.min_version > maximum
            {
                return Err(format!(
                    "Conflicting ranges for ID {} (through ID {requiring}): minimum v{} exceeds maximum v{maximum}",
                    edge.id, combined.min_version
                ));
            }
            if self.done.contains(&edge.id) {
                continue;
            }
            let peer = self.peers.get(&edge.id).copied().ok_or_else(|| format!(
                "Unknown dependency metadata for ID {} (required by ID {requiring}); select a catalog that declares this revision",
                edge.id
            ))?;
            if peer.architecture != self.expected_arch {
                return Err(format!(
                    "Incompatible target for ID {} (architecture {} instead of {})",
                    edge.id, peer.architecture, self.expected_arch
                ));
            }
            self.active.push(edge.id);
            self.visit(&peer.dependencies)?;
            self.active.pop();
            self.done.insert(edge.id);
            self.order.push(edge.id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> Spec {
        Spec {
            id: 1,
            version: 1,
            name: "Root".into(),
            stack: 128,
            target: Target::Esp32C3,
        }
    }

    fn dep(id: u32, min_version: u32, max_version: Option<u32>) -> Dependency {
        Dependency {
            id,
            min_version,
            max_version,
        }
    }

    fn peer(id: u32, version: u32, dependencies: Vec<Dependency>) -> Peer {
        Peer {
            id,
            version,
            architecture: root().target.architecture(),
            dependencies,
        }
    }

    fn resolve_graph(deps: Vec<Dependency>, peers: Vec<Peer>) -> Result<Plan, String> {
        resolve(&root(), &deps, Catalog { schema: 1, peers })
    }

    #[test]
    fn intersect_inclusive_diamond_in_dependency_first_order() {
        let plan = resolve_graph(
            vec![dep(3, 1, None), dep(2, 1, None)],
            vec![
                peer(3, 1, vec![dep(4, 3, Some(5))]),
                peer(4, 3, vec![]),
                peer(2, 1, vec![dep(4, 1, Some(3))]),
            ],
        )
        .unwrap();
        assert_eq!(
            plan.steps
                .iter()
                .map(|step| step.requirement.clone())
                .collect::<Vec<_>>(),
            [dep(4, 3, Some(3)), dep(2, 1, None), dep(3, 1, None)],
        );
        let app = App {
            id: 2,
            version: 1,
            code_bytes: 32,
            stack_bytes: 128,
            name: "Peer".into(),
        };
        let report = plan.lines(Some(&[
            app.clone(),
            App {
                id: 3,
                version: 2,
                ..app.clone()
            },
        ]));
        assert!(report[1].contains("not installed"));
        assert!(report[2].contains("installed revision matches"));
        assert!(report[3].contains("metadata is unknown"));
        assert!(plan.lines(Some(&[app.clone(), app]))[2].contains("ambiguous"));
        assert!(plan.lines(None)[1].contains("not read"));
    }

    #[test]
    fn rejects_conflicts_and_out_of_range_catalog_revision() {
        let error = resolve_graph(
            vec![dep(2, 1, None), dep(3, 1, None)],
            vec![
                peer(2, 1, vec![dep(4, 1, Some(2))]),
                peer(3, 1, vec![dep(4, 3, None)]),
                peer(4, 2, vec![]),
            ],
        )
        .unwrap_err();
        assert!(error.contains("Conflicting ranges for ID 4"));
        assert!(
            resolve_graph(vec![dep(2, 1, Some(3))], vec![peer(2, 4, vec![])])
                .unwrap_err()
                .contains("catalog v4 is out of range")
        );
    }

    #[test]
    fn rejects_cycles_and_missing_transitive_metadata() {
        assert!(
            resolve_graph(
                vec![dep(2, 1, None)],
                vec![
                    peer(2, 1, vec![dep(3, 1, None)]),
                    peer(3, 1, vec![dep(1, 1, None)])
                ],
            )
            .unwrap_err()
            .contains("1 → 2 → 3 → 1")
        );
        assert!(
            resolve_graph(
                vec![dep(2, 1, None)],
                vec![
                    peer(2, 1, vec![dep(3, 1, None)]),
                    peer(3, 1, vec![dep(2, 1, None)])
                ],
            )
            .unwrap_err()
            .contains("2 → 3 → 2")
        );
        assert!(
            resolve_graph(
                vec![dep(2, 1, None)],
                vec![peer(2, 1, vec![dep(3, 1, None)])],
            )
            .unwrap_err()
            .contains("Unknown dependency metadata for ID 3 (required by ID 2)")
        );
    }

    #[test]
    fn rejects_ambiguity_wrong_target_and_implicit_leaf() {
        assert!(
            resolve_graph(
                vec![dep(2, 1, None)],
                vec![peer(2, 1, vec![]), peer(2, 2, vec![])],
            )
            .unwrap_err()
            .contains("Ambiguous catalog")
        );
        assert!(
            resolve_graph(
                vec![dep(2, 1, None)],
                vec![Peer {
                    architecture: Target::Esp32C6.architecture(),
                    ..peer(2, 1, vec![])
                }],
            )
            .unwrap_err()
            .contains("Incompatible target")
        );
        assert!(
            resolve_graph(
                vec![dep(2, 1, None)],
                vec![peer(2, 1, vec![dep(3, 1, None), dep(3, 1, None)])],
            )
            .unwrap_err()
            .contains("Duplicate dependency")
        );
        assert!(
            serde_json::from_str::<Catalog>(
                r#"{"schema":1,"peers":[{"id":2,"version":1,"architecture":1}]}"#
            )
            .is_err()
        );
        assert!(
            resolve_graph(vec![], (2..=34).map(|id| peer(id, 1, vec![])).collect())
                .unwrap_err()
                .contains("at most 32")
        );
    }
}
