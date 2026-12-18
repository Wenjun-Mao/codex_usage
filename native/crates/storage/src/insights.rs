use crate::{
    inventory::{Entry, Inventory},
    project::{fold, normalize},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap, HashSet},
};

const GIB: u64 = 1 << 30;

#[derive(Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Root<'a> {
    Real(&'a str),
    Missing(&'a str),
    Cycle(&'a str),
}

pub(crate) struct Tree<'a> {
    pub id: String,
    pub entries: Vec<&'a Entry>,
    primary: &'a Entry,
    root: Root<'a>,
}

fn priority(entry: &Entry) -> (bool, Reverse<i64>, String) {
    (
        !entry.source.active,
        Reverse(entry.source.stamp.mtime),
        fold(&entry.source.path.to_string_lossy()),
    )
}

pub(crate) fn groups(inventory: &Inventory) -> Vec<Tree<'_>> {
    let mut nodes = HashMap::new();
    for file in &inventory.files {
        nodes
            .entry(file.meta.id.as_str())
            .and_modify(|primary: &mut &Entry| {
                if priority(file) < priority(primary) {
                    *primary = file;
                }
            })
            .or_insert(file);
    }
    // Iterative path compression keeps both long chains and cycles stack safe.
    let mut resolved = HashMap::new();
    for &start in nodes.keys() {
        if resolved.contains_key(start) {
            continue;
        }
        let mut path: Vec<&str> = Vec::new();
        let mut seen = HashMap::new();
        let mut id = start;
        let result = loop {
            if let Some(root) = resolved.get(id) {
                break *root;
            }
            let Some(node) = nodes.get(id) else {
                break Root::Missing(id);
            };
            if let Some(i) = seen.insert(id, path.len()) {
                break Root::Cycle(path[i..].iter().min().unwrap());
            }
            path.push(id);
            if !node.meta.child {
                break Root::Real(id);
            }
            if node.meta.parent.is_empty() {
                break Root::Missing(id);
            }
            id = &node.meta.parent;
        };
        for id in path {
            resolved.insert(id, result);
        }
    }
    let mut groups = std::collections::BTreeMap::new();
    for file in &inventory.files {
        groups
            .entry(resolved[file.meta.id.as_str()])
            .or_insert_with(Vec::new)
            .push(file);
    }
    let mut reserved: HashSet<String> = nodes.keys().map(|s| s.to_string()).collect();
    groups
        .into_iter()
        .map(|(root, entries)| {
            let (mut id, primary) = match root {
                Root::Real(id) => (id.to_owned(), nodes[id]),
                Root::Missing(id) => (
                    format!("missing:{id}"),
                    *entries.iter().min_by_key(|e| priority(e)).unwrap(),
                ),
                Root::Cycle(id) => (
                    format!("cycle:{id}"),
                    *entries.iter().min_by_key(|e| priority(e)).unwrap(),
                ),
            };
            if !matches!(root, Root::Real(_)) {
                // A literal session ID must never select or merge a synthetic tree.
                while !reserved.insert(id.clone()) {
                    id.insert(0, ':');
                }
            }
            Tree {
                id,
                entries,
                primary,
                root,
            }
        })
        .collect()
}

fn share(n: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        n as f64 / total as f64
    }
}

fn amplified(complete: bool, bytes: u64, total: u64) -> bool {
    complete && bytes >= GIB && bytes >= total.div_ceil(2)
}

impl Tree<'_> {
    fn title(&self, inventory: &Inventory) -> String {
        let short = |s: &str| s.chars().take(8).collect::<String>();
        match self.root {
            Root::Missing(id) => format!("Root missing ({})", short(id)),
            Root::Cycle(id) => format!("Task relationship cycle ({})", short(id)),
            Root::Real(id) => inventory
                .titles
                .get(id)
                .unwrap_or(&self.primary.meta.project.label)
                .clone(),
        }
    }

    pub(crate) fn selected(&self, keys: &HashSet<String>) -> bool {
        let project = &self.primary.meta.project;
        keys.is_empty()
            || keys.contains(&project.key)
            || project.aliases.iter().any(|k| keys.contains(k))
    }

    pub fn payload(&self, inventory: &Inventory, corpus: u64) -> Value {
        let mut root = 0;
        let mut active_root = 0;
        let mut active_compacted = 0;
        let mut total = 0;
        let mut active = 0;
        let mut active_files = 0usize;
        let mut tasks = HashSet::new();
        let mut diagnostics = BTreeSet::new();
        let mut large_count = 0;
        let mut large_bytes = 0;
        let mut complete = true;
        let mut analyzed = None;
        let (mut compacted, mut records, mut largest, mut media, mut occurrences) = (0, 0, 0, 0, 0);
        for entry in &self.entries {
            let meta = &entry.meta;
            let size = entry.source.stamp.size;
            let is_root = matches!(self.root,Root::Real(id) if meta.id==id);
            total += size;
            tasks.insert(&meta.id);
            if !meta.diagnostic.is_empty() {
                diagnostics.insert(&meta.diagnostic);
            }
            if is_root && !meta.child {
                root += size;
            }
            if entry.source.active {
                active += size;
                active_files += 1;
                if is_root {
                    active_root += size;
                }
            }
            if !is_root && size >= GIB {
                large_count += 1;
                large_bytes += size;
            }
            if let Some(d) = &entry.diagnostic {
                let m = &d.metrics;
                complete &= d.current && m.unknown == 0;
                *analyzed.get_or_insert(0) += d.offset;
                compacted += m.bytes;
                records += m.records;
                largest = largest.max(m.largest);
                media += m.media_records;
                occurrences += m.occurrences;
                if is_root && entry.source.active {
                    active_compacted += m.bytes;
                }
            } else {
                complete = false;
            }
        }
        let status = if complete {
            "complete"
        } else if analyzed.is_some() {
            "partial"
        } else {
            "not_analyzed"
        };
        let analyzed = analyzed.unwrap_or(0);
        let duplicates = self.entries.len() - tasks.len();
        let history = amplified(complete, compacted, total);
        let project = &self.primary.meta.project;
        json!({
            "root_task_id":self.id,"title":self.title(inventory),
            "project_key":project.key,"project_label":project.label,"project_aliases":project.aliases,
            "root_bytes":root,"descendant_bytes":total-root,
            "descendant_count":tasks.len()-usize::from(matches!(self.root,Root::Real(_))),
            "active_file_count":active_files,"archived_file_count":self.entries.len()-active_files,
            "active_bytes":active,"archived_bytes":total-active,
            "physical_file_count":self.entries.len(),"total_bytes":total,"share":share(total,corpus),
            "has_missing_root":matches!(self.root,Root::Missing(_)),
            "has_relationship_cycle":matches!(self.root,Root::Cycle(_)),
            "duplicate_file_count":duplicates,"has_duplicate_task_id":duplicates>0,
            "metadata_diagnostics":diagnostics,"is_large_root":root>=GIB,"is_large_tree":total>=10*GIB,
            "analysis_status":status,"analyzed_bytes":analyzed,
            "analysis_coverage":if total==0 {1.0} else {share(analyzed,total)},
            "compacted_record_count":records,"compacted_bytes":compacted,"compacted_share":share(compacted,total),
            "largest_compacted_record_bytes":largest,"media_compacted_record_count":media,
            "embedded_media_occurrence_count":occurrences,
            "large_descendant_file_count":large_count,"large_descendant_bytes":large_bytes,
            "large_descendant_share":share(large_bytes,total),"active_root_compacted_bytes":active_compacted,
            "has_history_amplification":history,"has_media_amplification":history && occurrences>0,
            "has_active_root_history_risk":amplified(complete,active_compacted,active_root)
        })
    }
}

pub(crate) fn scope(project_keys: &[String]) -> HashSet<String> {
    project_keys
        .iter()
        .map(|k| normalize(k))
        .filter(|k| !k.is_empty())
        .collect()
}

pub(crate) fn scoped<'a>(inventory: &'a Inventory, project_keys: &[String]) -> Vec<Tree<'a>> {
    let keys = scope(project_keys);
    groups(inventory)
        .into_iter()
        .filter(|t| t.selected(&keys))
        .collect()
}

pub(crate) fn snapshot(inventory: &Inventory, project_keys: &[String]) -> Result<Value> {
    render(inventory, &scoped(inventory, project_keys))
}

pub(crate) fn render(inventory: &Inventory, trees: &[Tree<'_>]) -> Result<Value> {
    let mut diagnostics = BTreeSet::new();
    let mut counts = [0usize; 2];
    let mut sizes = [0u64; 2];
    for tree in trees {
        if matches!(tree.root, Root::Cycle(_)) {
            diagnostics.insert("task_relationship_cycle");
        }
        for entry in &tree.entries {
            if !entry.meta.diagnostic.is_empty() {
                diagnostics.insert(entry.meta.diagnostic.as_str());
            }
            let i = usize::from(entry.source.active);
            counts[i] += 1;
            sizes[i] += entry.source.stamp.size;
        }
    }
    let total = sizes[0] + sizes[1];
    let roots = inventory
        .roots
        .iter()
        .map(|(path, active)| {
            let i = usize::from(*active);
            json!({"path":path,"storage_state":if *active {"active"} else {"archived"},
            "exists":true,"jsonl_count":counts[i],"total_bytes":sizes[i]})
        })
        .collect::<Vec<_>>();
    let mut payloads: Vec<_> = trees.iter().map(|t| t.payload(inventory, total)).collect();
    payloads.sort_by_cached_key(|t| {
        (
            Reverse(t["total_bytes"].as_u64().unwrap()),
            fold(t["title"].as_str().unwrap()),
            t["root_task_id"].as_str().unwrap().to_owned(),
        )
    });
    let root: u64 = payloads
        .iter()
        .map(|t| t["root_bytes"].as_u64().unwrap())
        .sum();
    Ok(json!({
        "schema_version":4,
        "totals":{"total_bytes":total,"root_bytes":root,"descendant_bytes":total-root,
            "active_bytes":sizes[1],"archived_bytes":sizes[0],"physical_file_count":counts[0]+counts[1],
            "task_tree_count":trees.len()},
        "thresholds":{"high_inherited_root_bytes":GIB,"large_task_tree_bytes":10*GIB},
        "roots":roots,"task_trees":payloads,"diagnostics":diagnostics
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_gates_positive_tree_and_active_root_claims() {
        use crate::{
            inventory::{Source, Stamp},
            metadata::Metadata,
            scan::Diagnostic,
        };
        let file = |id: &str, child: bool| Entry {
            source: Source {
                path: format!("{id}.jsonl").into(),
                active: !child,
                stamp: Stamp {
                    size: GIB,
                    mtime: 0,
                    device: 1,
                    inode: 1,
                    change: (0, 0),
                },
            },
            meta: Metadata {
                id: id.to_owned(),
                parent: "root".into(),
                child,
                project: crate::project::resolve(id, "", ""),
                diagnostic: String::new(),
            },
            diagnostic: Some(Diagnostic {
                current: true,
                offset: GIB,
                head: String::new(),
                boundary: String::new(),
                metrics: if child {
                    Default::default()
                } else {
                    crate::content::Metrics {
                        records: 1,
                        bytes: GIB,
                        largest: GIB,
                        media_records: 1,
                        occurrences: 2,
                        unknown: 0,
                    }
                },
            }),
        };
        let mut inventory = Inventory {
            roots: vec![],
            titles: HashMap::new(),
            files: vec![file("root", false), file("sub", true)],
        };
        let complete = snapshot(&inventory, &[]).unwrap();
        let tree = &complete["task_trees"][0];
        assert_eq!(tree["compacted_share"], 0.5);
        assert_eq!(tree["large_descendant_share"], 0.5);
        inventory.files[1]
            .diagnostic
            .as_mut()
            .unwrap()
            .metrics
            .unknown = 1;
        let partial = snapshot(&inventory, &[]).unwrap();
        for flag in [
            "has_history_amplification",
            "has_media_amplification",
            "has_active_root_history_risk",
        ] {
            assert_eq!(tree[flag], true);
            assert_eq!(partial["task_trees"][0][flag], false);
        }
    }

    #[test]
    fn amplification_is_inclusive_and_requires_complete_coverage() {
        assert!(amplified(true, GIB, 2 * GIB));
        assert!(!amplified(true, GIB, 2 * GIB + 1));
        assert!(!amplified(true, GIB - 1, GIB));
        assert!(!amplified(false, GIB, GIB));
    }
}
