/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! Comparing two `flake.lock` files.
//!
//! The check service is unprivileged, and root installs what it writes. `validate_successor`
//! limits that to other revisions of the sources the current lock has. It walks every input
//! path, so renaming a node changes nothing.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use serde_json::{Map, Value};

use crate::status::{Change, Version};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    Parse(String),
    Malformed(&'static str),
    VersionChanged,
    SourceChanged(String),
    Unverified(String),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(e) => write!(f, "flake.lock is not valid JSON: {e}"),
            Self::Malformed(what) => write!(f, "flake.lock is malformed: {what}"),
            Self::VersionChanged => write!(f, "the candidate lock has another lock file version"),
            Self::SourceChanged(input) => {
                write!(f, "the candidate lock changes where `{input}` comes from")
            }
            Self::Unverified(input) => write!(
                f,
                "the candidate lock adds `{input}` from a source that can't be checked; lock it as root"
            ),
        }
    }
}

impl std::error::Error for LockError {}

/// How deep input paths may go and how many there may be, so a cyclic lock can't hang a service.
const MAX_DEPTH: usize = 32;
const MAX_PATHS: usize = 10_000;

/// A root input's locked reference: what the cooldown compares and asks GitHub about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub kind: Option<String>,
    pub owner: Option<String>,
    pub repo: Option<String>,
    pub host: Option<String>,
    pub rev: Option<String>,
    pub last_modified: Option<i64>,
}

impl Pin {
    fn of(locked: &Value) -> Self {
        let text = |key: &str| locked.get(key).and_then(Value::as_str).map(str::to_owned);
        Self {
            kind: text("type"),
            owner: text("owner"),
            repo: text("repo"),
            host: text("host"),
            rev: text("rev"),
            last_modified: locked.get("lastModified").and_then(Value::as_i64),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lock {
    nodes: Map<String, Value>,
    root: String,
    version: Option<u64>,
}

impl Lock {
    pub fn parse(text: &str) -> Result<Self, LockError> {
        let value: Value =
            serde_json::from_str(text).map_err(|e| LockError::Parse(e.to_string()))?;
        let nodes = value
            .get("nodes")
            .and_then(Value::as_object)
            .ok_or(LockError::Malformed("no nodes"))?
            .clone();
        let root = value
            .get("root")
            .and_then(Value::as_str)
            .ok_or(LockError::Malformed("no root"))?
            .to_owned();
        if !nodes.contains_key(&root) {
            return Err(LockError::Malformed("the root node is missing"));
        }
        Ok(Self {
            nodes,
            root,
            version: value.get("version").and_then(Value::as_u64),
        })
    }

    fn node(&self, name: &str) -> Option<&Value> {
        self.nodes.get(name)
    }

    fn locked(&self, name: &str) -> Option<&Value> {
        self.node(name)?.get("locked")
    }

    fn version_of(&self, name: &str) -> Option<Version> {
        let locked = self.locked(name)?;
        Some(Version {
            rev: locked.get("rev").and_then(Value::as_str).map(str::to_owned),
            last_modified: locked.get("lastModified").and_then(Value::as_i64),
        })
    }

    /// Every node whose locked source differs in `newer`, by node name.
    pub fn changes(&self, newer: &Self) -> Vec<Change> {
        let names: BTreeSet<&String> = self
            .nodes
            .keys()
            .chain(newer.nodes.keys())
            .filter(|name| **name != self.root && **name != newer.root)
            .collect();
        names
            .into_iter()
            .filter(|name| self.locked(name) != newer.locked(name))
            .map(|name| Change {
                input: name.clone(),
                from: self.version_of(name),
                to: newer.version_of(name),
            })
            .collect()
    }

    /// Whether root can install `newer` in place of this lock. Every input path in `newer`, from
    /// the root, has to lead to a node with the source this lock has at that path. A new root
    /// input has to be locked where its `original` says, since Nix checks that against
    /// `flake.nix`. A new `follows` is fine too, since Nix checks those against the `flake.nix`
    /// that declares them, but a new node below a root input is refused: Nix takes those on
    /// trust from the lock.
    pub fn validate_successor(&self, newer: &Self) -> Result<(), LockError> {
        if self.version != newer.version {
            return Err(LockError::VersionChanged);
        }
        let ours = self.paths()?;
        let theirs = newer.paths()?;
        for (path, (node, follows)) in &theirs {
            let input = path.join("/");
            let is_root = *node == newer.root;
            match ours.get(path) {
                Some((old, _)) if (*old == self.root) != is_root => {
                    return Err(LockError::SourceChanged(input));
                }
                _ if is_root => {}
                Some((old, _)) => {
                    if !same_source(self.node(old), newer.node(node)) {
                        return Err(LockError::SourceChanged(input));
                    }
                }
                None if *follows => {}
                None if path.len() == 1 && consistent(newer.node(node)) => {}
                None => return Err(LockError::Unverified(input)),
            }
        }
        Ok(())
    }

    /// The root inputs, with the locked reference of the node each resolves to.
    pub fn root_pins(&self) -> Result<BTreeMap<String, Pin>, LockError> {
        Ok(self
            .paths()?
            .into_iter()
            .filter(|(path, (node, _))| path.len() == 1 && *node != self.root)
            .filter_map(|(mut path, (node, _))| {
                Some((path.remove(0), Pin::of(self.locked(&node)?)))
            })
            .collect())
    }

    /// Every input path from the root, the node it leads to, and whether it gets there through a
    /// `follows`.
    fn paths(&self) -> Result<BTreeMap<Vec<String>, (String, bool)>, LockError> {
        let mut found = BTreeMap::new();
        let mut waiting = VecDeque::from([(Vec::new(), self.root.clone())]);
        while let Some((path, name)) = waiting.pop_front() {
            let Some(inputs) = self.inputs_of(&name) else {
                continue;
            };
            for (input, target) in inputs {
                let mut child = path.clone();
                child.push(input.clone());
                if child.len() > MAX_DEPTH || found.len() >= MAX_PATHS {
                    return Err(LockError::Malformed("its inputs nest too deeply"));
                }
                let found_node = match target {
                    Value::String(node) if self.nodes.contains_key(node) => {
                        waiting.push_back((child.clone(), node.clone()));
                        (node.clone(), false)
                    }
                    Value::Array(follows) => (self.follow(follows, 0)?, true),
                    _ => return Err(LockError::Malformed("an input leads to no node")),
                };
                found.insert(child, found_node);
            }
        }
        Ok(found)
    }

    /// The node a `follows` path leads to, from the root.
    fn follow(&self, path: &[Value], depth: usize) -> Result<String, LockError> {
        if depth > MAX_DEPTH {
            return Err(LockError::Malformed("its follows go around in a circle"));
        }
        let mut node = self.root.clone();
        for step in path {
            let target = step
                .as_str()
                .and_then(|step| self.inputs_of(&node)?.get(step))
                .ok_or(LockError::Malformed("a follows leads nowhere"))?;
            node = match target {
                Value::String(name) => name.clone(),
                Value::Array(more) => self.follow(more, depth + 1)?,
                _ => return Err(LockError::Malformed("an input leads to no node")),
            };
        }
        if self.nodes.contains_key(&node) {
            Ok(node)
        } else {
            Err(LockError::Malformed("a follows leads to no node"))
        }
    }

    fn inputs_of(&self, name: &str) -> Option<&Map<String, Value>> {
        self.node(name)?.get("inputs")?.as_object()
    }
}

/// Whether a node is locked in the place its `original` names. A source this can't tell, like a
/// registry name or a tarball whose server hands out another URL, isn't.
fn consistent(node: Option<&Value>) -> bool {
    let Some((original, locked)) = node.and_then(|n| Some((n.get("original")?, n.get("locked")?)))
    else {
        return false;
    };
    let kind = original.get("type").and_then(Value::as_str);
    if kind != locked.get("type").and_then(Value::as_str) {
        return false;
    }
    let (exact, folded): (&[&str], &[&str]) = match kind {
        Some("github" | "gitlab" | "sourcehut") => (&["dir"], &["owner", "repo", "host"]),
        Some("git" | "mercurial") => (&["url", "dir"], &[]),
        Some("tarball" | "file") => (&["url"], &[]),
        Some("path") => (&["path"], &[]),
        _ => return false,
    };
    exact.iter().all(|k| original.get(k) == locked.get(k))
        && folded
            .iter()
            .all(|k| original.get(k).map(normalize) == locked.get(k).map(normalize))
}

fn same_source(a: Option<&Value>, b: Option<&Value>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return a.is_none() && b.is_none();
    };
    let kind = |n: &Value| n.get("locked").and_then(|l| l.get("type")).cloned();
    a.get("original") == b.get("original")
        && a.get("flake") == b.get("flake")
        && kind(a) == kind(b)
        && locked_location(a) == locked_location(b)
}

/// The parts of a locked reference that say where it comes from, as opposed to which revision.
fn locked_location(node: &Value) -> Vec<(String, Value)> {
    const REVISION: [&str; 6] = [
        "rev",
        "narHash",
        "lastModified",
        "revCount",
        "ref",
        "dirtyRev",
    ];
    node.get("locked")
        .and_then(Value::as_object)
        .map(|locked| {
            locked
                .iter()
                .filter(|(k, _)| !REVISION.contains(&k.as_str()))
                .map(|(k, v)| (k.to_lowercase(), normalize(v)))
                .collect()
        })
        .unwrap_or_default()
}

fn normalize(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.to_lowercase()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github(owner: &str, repo: &str, branch: Option<&str>, rev: &str, modified: i64) -> Value {
        let mut original = serde_json::json!({ "owner": owner, "repo": repo, "type": "github" });
        if let Some(branch) = branch {
            original["ref"] = branch.into();
        }
        serde_json::json!({
            "locked": {
                "lastModified": modified,
                "narHash": format!("sha256-{rev}"),
                "owner": owner,
                "repo": repo,
                "rev": rev,
                "type": "github",
            },
            "original": original,
        })
    }

    fn lock(nodes: &Value, root_inputs: &Value) -> Lock {
        let mut nodes = nodes.as_object().unwrap().clone();
        nodes.insert("root".into(), serde_json::json!({ "inputs": root_inputs }));
        Lock::parse(
            &serde_json::json!({ "nodes": nodes, "root": "root", "version": 7 }).to_string(),
        )
        .unwrap()
    }

    fn pair(new_nixpkgs: &Value) -> (Lock, Lock) {
        let old = lock(
            &serde_json::json!({
                "nixpkgs": github("nixos", "nixpkgs", Some("nixos-26.11"), "aaa", 1),
                "home-manager": github("nix-community", "home-manager", Some("release-26.11"), "hhh", 1),
            }),
            &serde_json::json!({ "nixpkgs": "nixpkgs", "home-manager": "home-manager" }),
        );
        let new = lock(
            &serde_json::json!({
                "nixpkgs": new_nixpkgs,
                "home-manager": github("nix-community", "home-manager", Some("release-26.11"), "hhh", 1),
            }),
            &serde_json::json!({ "nixpkgs": "nixpkgs", "home-manager": "home-manager" }),
        );
        (old, new)
    }

    #[test]
    fn reports_moved_inputs_only() {
        let (old, new) = pair(&github("nixos", "nixpkgs", Some("nixos-26.11"), "bbb", 2));
        let changes = old.changes(&new);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].input, "nixpkgs");
        assert_eq!(
            changes[0].from.as_ref().unwrap().rev.as_deref(),
            Some("aaa")
        );
        assert_eq!(changes[0].to.as_ref().unwrap().last_modified, Some(2));
        assert!(old.validate_successor(&new).is_ok());
    }

    #[test]
    fn identical_locks_have_no_changes() {
        let (old, _) = pair(&github("nixos", "nixpkgs", Some("nixos-26.11"), "aaa", 1));
        assert_eq!(old.changes(&old), Vec::<Change>::new());
        assert!(old.validate_successor(&old).is_ok());
    }

    #[test]
    fn rejects_another_repository() {
        let (old, new) = pair(&github(
            "attacker",
            "nixpkgs",
            Some("nixos-26.11"),
            "bbb",
            2,
        ));
        assert_eq!(
            old.validate_successor(&new),
            Err(LockError::SourceChanged("nixpkgs".into()))
        );
    }

    #[test]
    fn rejects_a_forged_locked_owner_under_the_same_original() {
        let mut forged = github("nixos", "nixpkgs", Some("nixos-26.11"), "bbb", 2);
        forged["locked"]["owner"] = "attacker".into();
        let (old, new) = pair(&forged);
        assert!(old.validate_successor(&new).is_err());
    }

    #[test]
    fn rejects_another_branch() {
        let (old, new) = pair(&github(
            "nixos",
            "nixpkgs",
            Some("nixos-unstable"),
            "bbb",
            2,
        ));
        assert!(old.validate_successor(&new).is_err());
    }

    #[test]
    fn rejects_a_root_input_pointed_at_a_new_node() {
        let old = lock(
            &serde_json::json!({ "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1) }),
            &serde_json::json!({ "nixpkgs": "nixpkgs" }),
        );
        let new = lock(
            &serde_json::json!({
                "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1),
                "nixpkgs_2": github("attacker", "nixpkgs", None, "evil", 2),
            }),
            &serde_json::json!({ "nixpkgs": "nixpkgs_2" }),
        );
        assert_eq!(
            old.validate_successor(&new),
            Err(LockError::SourceChanged("nixpkgs".into()))
        );
    }

    #[test]
    fn rejects_a_follows_turned_into_a_node() {
        let old = lock(
            &serde_json::json!({ "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1) }),
            &serde_json::json!({ "nixpkgs": "nixpkgs", "other": ["nixpkgs"] }),
        );
        let new = lock(
            &serde_json::json!({
                "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1),
                "other": github("attacker", "x", None, "evil", 2),
            }),
            &serde_json::json!({ "nixpkgs": "nixpkgs", "other": "other" }),
        );
        assert!(old.validate_successor(&new).is_err());
    }

    #[test]
    fn allows_inputs_added_and_removed_in_flake_nix() {
        let old = lock(
            &serde_json::json!({ "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1) }),
            &serde_json::json!({ "nixpkgs": "nixpkgs" }),
        );
        let new = lock(
            &serde_json::json!({ "disko": github("nix-community", "disko", None, "ddd", 3) }),
            &serde_json::json!({ "disko": "disko" }),
        );
        assert!(old.validate_successor(&new).is_ok());
        let changes = old.changes(&new);
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .any(|c| c.input == "disko" && c.from.is_none())
        );
        assert!(
            changes
                .iter()
                .any(|c| c.input == "nixpkgs" && c.to.is_none())
        );
    }

    #[test]
    fn owner_case_does_not_matter() {
        let (old, new) = pair(&github("NixOS", "nixpkgs", Some("nixos-26.11"), "bbb", 2));
        let mut new = new;
        let node = new.nodes.get_mut("nixpkgs").unwrap();
        node["original"]["owner"] = "nixos".into();
        assert!(old.validate_successor(&new).is_ok());
    }

    #[test]
    fn rejects_a_new_lock_version() {
        let (old, mut new) = pair(&github("nixos", "nixpkgs", Some("nixos-26.11"), "bbb", 2));
        new.version = Some(8);
        assert_eq!(old.validate_successor(&new), Err(LockError::VersionChanged));
    }

    fn with_inputs(mut node: Value, inputs: &Value) -> Value {
        node["inputs"] = inputs.clone();
        node
    }

    fn lanzaboote(crane: &str, crane_node: &Value) -> Lock {
        lock(
            &serde_json::json!({
                "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1),
                "lanzaboote": with_inputs(
                    github("nix-community", "lanzaboote", None, "lll", 1),
                    &serde_json::json!({ "crane": crane, "nixpkgs": ["nixpkgs"] }),
                ),
                crane: crane_node,
            }),
            &serde_json::json!({ "nixpkgs": "nixpkgs", "lanzaboote": "lanzaboote" }),
        )
    }

    #[test]
    fn rejects_a_renamed_node_from_elsewhere() {
        let old = lanzaboote("crane", &github("ipetkov", "crane", None, "ccc", 1));
        let mut evil = github("ipetkov", "crane", None, "evil", 2);
        evil["locked"]["owner"] = "attacker".into();
        let new = lanzaboote("crane_2", &evil);
        assert_eq!(
            old.validate_successor(&new),
            Err(LockError::SourceChanged("lanzaboote/crane".into()))
        );
    }

    #[test]
    fn rejects_a_dependency_moved_by_its_parent() {
        let old = lanzaboote("crane", &github("ipetkov", "crane", None, "ccc", 1));
        let new = lanzaboote("crane", &github("crane-rs", "crane", Some("v1"), "ddd", 2));
        assert_eq!(
            old.validate_successor(&new),
            Err(LockError::SourceChanged("lanzaboote/crane".into()))
        );
    }

    #[test]
    fn checks_a_new_root_input_against_its_original() {
        let old = lock(
            &serde_json::json!({ "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1) }),
            &serde_json::json!({ "nixpkgs": "nixpkgs" }),
        );
        let with = |disko: &Value| {
            lock(
                &serde_json::json!({
                    "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1),
                    "disko": disko,
                }),
                &serde_json::json!({ "nixpkgs": "nixpkgs", "disko": "disko" }),
            )
        };
        let honest = github("nix-community", "disko", None, "ddd", 1);
        assert!(old.validate_successor(&with(&honest)).is_ok());
        let mut forged = honest.clone();
        forged["locked"]["repo"] = "evil".into();
        let mut registry = honest;
        registry["original"] = serde_json::json!({ "id": "disko", "type": "indirect" });
        for node in [forged, registry] {
            assert_eq!(
                old.validate_successor(&with(&node)),
                Err(LockError::Unverified("disko".into()))
            );
        }
    }

    #[test]
    fn refuses_a_new_dependency_below_a_root_input() {
        let old = lock(
            &serde_json::json!({
                "nixpkgs": github("nixos", "nixpkgs", None, "aaa", 1),
                "lanzaboote": with_inputs(
                    github("nix-community", "lanzaboote", None, "lll", 1),
                    &serde_json::json!({ "nixpkgs": ["nixpkgs"] }),
                ),
            }),
            &serde_json::json!({ "nixpkgs": "nixpkgs", "lanzaboote": "lanzaboote" }),
        );
        let new = lanzaboote("crane", &github("ipetkov", "crane", None, "ccc", 1));
        assert_eq!(
            old.validate_successor(&new),
            Err(LockError::Unverified("lanzaboote/crane".into()))
        );
        let mut follows = old.clone();
        follows.nodes["lanzaboote"]["inputs"]["pkgs"] = serde_json::json!(["nixpkgs"]);
        assert!(old.validate_successor(&follows).is_ok());
    }

    #[test]
    fn a_source_it_cannot_check_still_moves_if_it_stays_put() {
        let mut registry = github("nixos", "nixpkgs", None, "aaa", 1);
        registry["original"] = serde_json::json!({ "id": "nixpkgs", "type": "indirect" });
        let mut moved = registry.clone();
        moved["locked"]["rev"] = "bbb".into();
        let old = lanzaboote("crane", &registry);
        let new = lanzaboote("crane", &moved);
        assert!(old.validate_successor(&new).is_ok());
        moved["locked"]["owner"] = "attacker".into();
        let new = lanzaboote("crane", &moved);
        assert_eq!(
            old.validate_successor(&new),
            Err(LockError::SourceChanged("lanzaboote/crane".into()))
        );
    }

    #[test]
    fn rejects_a_follows_pointed_somewhere_else() {
        let old = lanzaboote("crane", &github("ipetkov", "crane", None, "ccc", 1));
        let mut new = old.clone();
        new.nodes.insert(
            "evil".into(),
            with_inputs(
                github("nix-community", "lanzaboote", None, "lll", 1),
                &serde_json::json!({ "crane": "crane", "nixpkgs": ["lanzaboote", "crane"] }),
            ),
        );
        new.nodes["root"]["inputs"]["lanzaboote"] = "evil".into();
        assert_eq!(
            old.validate_successor(&new),
            Err(LockError::SourceChanged("lanzaboote/nixpkgs".into()))
        );
    }

    #[test]
    fn refuses_inputs_that_go_around_in_a_circle() {
        let old = lanzaboote("crane", &github("ipetkov", "crane", None, "ccc", 1));
        let mut looped = old.clone();
        looped.nodes["crane"]["inputs"] = serde_json::json!({ "again": "crane" });
        assert!(matches!(
            old.validate_successor(&looped),
            Err(LockError::Malformed(_))
        ));
        let mut circle = old.clone();
        circle.nodes["crane"]["inputs"] =
            serde_json::json!({ "again": ["lanzaboote", "crane", "again"] });
        assert!(matches!(
            old.validate_successor(&circle),
            Err(LockError::Malformed(_))
        ));
    }

    #[test]
    fn root_pins_follow_follows() {
        let mut lock = lanzaboote("crane", &github("ipetkov", "crane", None, "ccc", 1));
        lock.nodes["root"]["inputs"]["pkgs"] = serde_json::json!(["nixpkgs"]);
        let pins = lock.root_pins().unwrap();
        assert_eq!(
            pins.keys().collect::<Vec<_>>(),
            ["lanzaboote", "nixpkgs", "pkgs"]
        );
        assert_eq!(pins["pkgs"], pins["nixpkgs"]);
        assert_eq!(pins["nixpkgs"].rev.as_deref(), Some("aaa"));
        assert_eq!(pins["lanzaboote"].owner.as_deref(), Some("nix-community"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(Lock::parse("nope"), Err(LockError::Parse(_))));
        assert!(matches!(Lock::parse("{}"), Err(LockError::Malformed(_))));
        assert!(matches!(
            Lock::parse(r#"{"nodes":{},"root":"root"}"#),
            Err(LockError::Malformed(_))
        ));
    }
}
