use crate::GIB;
use crate::advisors::Duplicate;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
};
use sysinfo::System;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Report {
    pub sessions: Vec<Session>,
    pub unattributed: Option<Total>,
    pub servers: Vec<Total>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Session {
    pub agent: String,
    pub pid: u32,
    pub total: Total,
    pub duplicates: Vec<Duplicate>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Total {
    pub server: String,
    pub processes: usize,
    pub working_set_gb: f64,
}

impl Total {
    fn add(&mut self, bytes: u64) {
        self.processes += 1;
        self.working_set_gb += bytes as f64 / GIB;
    }
}

struct Node<'a> {
    parent: Option<u32>,
    start: u64,
    name: String,
    command: &'a [OsString],
    bytes: u64,
}

impl Node<'_> {
    fn agent(&self) -> Option<&'static str> {
        match self.name.as_str() {
            "claude.exe" => Some("Claude"),
            "codex.exe" => Some("Codex"),
            "opencode.exe" => Some("OpenCode"),
            "t3.exe" | "t3code.exe" | "t3 code.exe" | "t3 code (nightly).exe"
                if !self
                    .command
                    .iter()
                    .any(|arg| arg.to_string_lossy().starts_with("--type=")) =>
            {
                Some("T3")
            }
            _ => None,
        }
    }

    fn server(&self) -> Option<&str> {
        if self.agent().is_some() {
            return None;
        }
        let signatures = [
            ("@playwright/mcp", "playwright-mcp"),
            ("playwright-mcp", "playwright-mcp"),
            ("windows-mcp", "windows-mcp"),
            ("cc-memory-shared", "cc-memory-shared"),
            ("browser-use", "browser-use"),
            ("py-exec-mcp", "py-exec-mcp"),
        ];
        if self.name.ends_with("-mcp.exe") {
            return self.name.strip_suffix(".exe");
        }
        for (signature, server) in signatures {
            if self.name.strip_suffix(".exe") == Some(signature) {
                return Some(server);
            }
        }
        if matches!(
            self.name.as_str(),
            "node.exe"
                | "python.exe"
                | "pythonw.exe"
                | "uv.exe"
                | "uvx.exe"
                | "pwsh.exe"
                | "powershell.exe"
                | "cmd.exe"
                | "bun.exe"
        ) {
            for arg in self.command {
                let normalized = arg
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                for (signature, server) in signatures {
                    if normalized.contains(signature) {
                        return Some(server);
                    }
                }
            }
        }
        None
    }
}

fn parent(nodes: &BTreeMap<u32, Node<'_>>, pid: u32) -> Option<u32> {
    let child = nodes.get(&pid)?;
    let parent = child.parent?;
    (parent != pid && nodes.get(&parent)?.start <= child.start).then_some(parent)
}

fn ancestry(nodes: &BTreeMap<u32, Node<'_>>, pid: u32) -> impl Iterator<Item = u32> {
    std::iter::successors(parent(nodes, pid), |pid| parent(nodes, *pid)).take(32)
}

pub(crate) fn collect(system: &System) -> Report {
    let nodes = system
        .processes()
        .iter()
        .map(|(pid, process)| {
            (
                pid.as_u32(),
                Node {
                    parent: process.parent().map(|pid| pid.as_u32()),
                    start: process.start_time(),
                    name: process.name().to_string_lossy().to_ascii_lowercase(),
                    command: process.cmd(),
                    bytes: process.memory(),
                },
            )
        })
        .collect();
    group(&nodes)
}

fn group(nodes: &BTreeMap<u32, Node<'_>>) -> Report {
    let servers: BTreeMap<_, _> = nodes
        .iter()
        .filter_map(|(&pid, node)| Some((pid, node.server()?)))
        .collect();
    let mut totals = BTreeMap::<&str, Total>::new();
    let mut sessions = BTreeMap::<u32, Session>::new();
    let mut commands = BTreeMap::<(u32, &str, &[OsString]), BTreeMap<u32, u64>>::new();
    let mut unattributed = Total::default();
    for (&pid, &server) in &servers {
        let node = &nodes[&pid];
        totals
            .entry(server)
            .or_insert_with(|| Total {
                server: server.into(),
                ..Total::default()
            })
            .add(node.bytes);
        let mut root = pid;
        let owner = ancestry(nodes, pid).find_map(|ancestor| {
            let agent = nodes[&ancestor].agent();
            if agent.is_none() && servers.get(&ancestor) == Some(&server) {
                root = ancestor;
            }
            agent.map(|agent| (ancestor, agent))
        });
        let Some((owner, agent)) = owner else {
            unattributed.add(node.bytes);
            continue;
        };
        sessions
            .entry(owner)
            .or_insert_with(|| Session {
                agent: agent.into(),
                pid: owner,
                total: Total::default(),
                duplicates: Vec::new(),
            })
            .total
            .add(node.bytes);
        if !node.command.is_empty() {
            // Several launch shims can share a command within one server tree.
            // Only matching commands in independent branches suggest another registration.
            let branches = commands.entry((owner, server, node.command)).or_default();
            let bytes = branches.entry(root).or_default();
            *bytes = (*bytes).max(node.bytes);
        }
    }
    let mut reported = BTreeSet::new();
    for ((owner, server, _), branches) in commands {
        if branches.len() > 1
            && reported.insert((owner, server, branches.keys().copied().collect::<Vec<_>>()))
        {
            sessions
                .get_mut(&owner)
                .unwrap()
                .duplicates
                .push(Duplicate {
                    server: server.into(),
                    instances: branches.len(),
                    working_set_gb: branches.values().sum::<u64>() as f64 / GIB,
                });
        }
    }
    let sort_total = |a: &Total, b: &Total| {
        b.working_set_gb
            .total_cmp(&a.working_set_gb)
            .then(a.server.cmp(&b.server))
    };
    let mut sessions: Vec<_> = sessions.into_values().collect();
    sessions.sort_by(|a, b| sort_total(&a.total, &b.total).then(a.pid.cmp(&b.pid)));
    let mut servers: Vec<_> = totals.into_values().collect();
    servers.sort_by(sort_total);
    Report {
        sessions,
        unattributed: (unattributed.processes > 0).then_some(unattributed),
        servers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node<'a>(name: &str, parent: Option<u32>, start: u64, command: &'a [OsString]) -> Node<'a> {
        Node {
            parent,
            start,
            name: name.into(),
            command,
            bytes: 1024,
        }
    }

    #[test]
    fn walks_wrappers_to_the_nearest_session_and_rejects_reused_parent_pids() {
        let nodes = BTreeMap::from([
            (1, node("t3 code (nightly).exe", None, 1, &[])),
            (2, node("claude.exe", Some(1), 2, &[])),
            (3, node("cmd.exe", Some(2), 3, &[])),
            (4, node("windows-mcp.exe", Some(3), 4, &[])),
            (5, node("windows-mcp.exe", Some(3), 1, &[])),
            (6, node("lotuspulse-mcp.exe", Some(1), 3, &[])),
        ]);
        let report = group(&nodes);
        assert_eq!(
            report.sessions.iter().map(|s| s.pid).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(report.unattributed.unwrap().processes, 1);
        assert_eq!(report.servers[0].processes, 2);
    }

    #[test]
    fn flags_matching_commands_only_in_independent_branches_of_one_session() {
        let command = ["node.exe", "node_modules/@playwright/mcp/cli.js"].map(OsString::from);
        let other =
            ["node.exe", "node_modules/@playwright/mcp/cli.js", "--other"].map(OsString::from);
        let nodes = BTreeMap::from([
            (1, node("claude.exe", None, 1, &[])),
            (2, node("codex.exe", None, 1, &[])),
            (3, node("node.exe", Some(1), 2, &command)),
            (4, node("node.exe", Some(3), 2, &command)),
            (5, node("node.exe", Some(1), 2, &command)),
            (6, node("node.exe", Some(2), 2, &command)),
            (7, node("node.exe", Some(1), 2, &other)),
        ]);
        let report = group(&nodes);
        assert_eq!(report.sessions[0].duplicates.len(), 1);
        assert_eq!(report.sessions[0].duplicates[0].instances, 2);
        assert!(report.sessions[1].duplicates.is_empty());
        assert_eq!(report.servers[0].processes, 5);
    }
}
