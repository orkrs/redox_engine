//! Stage planning: system ordering constraints and parallel layers.

use std::any::TypeId;
use std::collections::{HashMap, HashSet, VecDeque};

use super::{SystemMeta, SystemOrder};

/// The ordering constraints of a stage contain a cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderCycle {
    /// Labels (or `#index` for unlabelled systems) of the systems that could not be placed.
    pub involved: Vec<String>,
}

impl std::fmt::Display for OrderCycle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "system ordering cycle among: {}",
            self.involved.join(", ")
        )
    }
}

impl std::error::Error for OrderCycle {}

/// Computes the execution order (a permutation of `0..orders.len()`) that satisfies all
/// `before`/`after` constraints. Among systems that are free to run, the one registered
/// first goes first, so unconstrained systems keep their registration order. Constraints
/// that name an unknown label are ignored.
pub fn resolve_system_order(orders: &[SystemOrder]) -> Result<Vec<usize>, OrderCycle> {
    let n = orders.len();
    let by_label: HashMap<&str, usize> = orders
        .iter()
        .enumerate()
        .filter_map(|(i, o)| o.label.map(|l| (l, i)))
        .collect();
    let mut indegree = vec![0usize; n];
    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut add_edge = |from: usize, to: usize| {
        if from != to && !edges[from].contains(&to) {
            edges[from].push(to);
            indegree[to] += 1;
        }
    };
    for (i, o) in orders.iter().enumerate() {
        for l in &o.after {
            if let Some(&j) = by_label.get(l) {
                add_edge(j, i);
            }
        }
        for l in &o.before {
            if let Some(&j) = by_label.get(l) {
                add_edge(i, j);
            }
        }
    }
    let mut ready: std::collections::BTreeSet<usize> =
        (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut out = Vec::with_capacity(n);
    while let Some(i) = ready.pop_first() {
        out.push(i);
        for &next in &edges[i] {
            indegree[next] -= 1;
            if indegree[next] == 0 {
                ready.insert(next);
            }
        }
    }
    if out.len() == n {
        return Ok(out);
    }
    let placed: HashSet<usize> = out.into_iter().collect();
    Err(OrderCycle {
        involved: (0..n)
            .filter(|i| !placed.contains(i))
            .map(|i| {
                orders[i]
                    .label
                    .map_or_else(|| format!("#{i}"), str::to_owned)
            })
            .collect(),
    })
}

/// Returns true when two parallel systems may run concurrently.
/// Access lists are tiny (declared resource types), so plain slice scans
/// beat building hash sets (F12-06).
pub fn access_compatible(a: &SystemMeta, b: &SystemMeta) -> bool {
    fn disjoint(x: &[TypeId], y: &[TypeId]) -> bool {
        x.iter().all(|t| !y.contains(t))
    }
    disjoint(&a.writes, &b.writes) && disjoint(&a.writes, &b.reads) && disjoint(&b.writes, &a.reads)
}

/// Topological layers of parallel systems within one stage (each layer runs in parallel).
pub fn parallel_layers(metas: &[SystemMeta]) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    parallel_layers_into_with(
        metas.len(),
        |i| &metas[i],
        &mut out,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut VecDeque::new(),
    );
    out
}

/// [`parallel_layers`] into caller-owned scratch buffers (F12-06): the outer
/// and inner layer vecs, indegree/edges and the ready queue are all reused
/// across calls, so steady-state flushes allocate nothing. `meta_at` maps a
/// batch position to its metadata (borrowed, never cloned).
pub fn parallel_layers_into_with<'m, F>(
    n: usize,
    meta_at: F,
    out: &mut Vec<Vec<usize>>,
    indegree: &mut Vec<usize>,
    edges: &mut Vec<Vec<usize>>,
    ready: &mut VecDeque<usize>,
) where
    F: Fn(usize) -> &'m SystemMeta,
{
    fn take_inner(pool: &mut Vec<Vec<usize>>) -> Vec<usize> {
        pool.pop().map_or_else(Vec::new, |mut v| {
            v.clear();
            v
        })
    }
    if n == 0 {
        out.clear();
        return;
    }
    let mut layer_pool = std::mem::take(out);
    let mut edge_pool = std::mem::take(edges);
    indegree.clear();
    indegree.resize(n, 0);
    edges.clear();
    for _ in 0..n {
        edges.push(take_inner(&mut edge_pool));
    }

    for i in 0..n {
        for j in (i + 1)..n {
            if !access_compatible(meta_at(i), meta_at(j)) {
                // i must finish before j when they conflict (stable registration order).
                edges[i].push(j);
                indegree[j] += 1;
            }
        }
    }

    ready.clear();
    ready.extend((0..n).filter(|&i| indegree[i] == 0));
    let mut processed = 0usize;

    while !ready.is_empty() {
        let mut layer = take_inner(&mut layer_pool);
        let batch_len = ready.len();
        for _ in 0..batch_len {
            let idx = ready.pop_front().expect("ready queue");
            layer.push(idx);
            processed += 1;
            for &next in &edges[idx] {
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    ready.push_back(next);
                }
            }
        }
        out.push(layer);
    }

    if processed != n {
        // Cycle or unresolved conflict — fall back to sequential layers of size 1.
        out.clear();
        for i in 0..n {
            let mut single = take_inner(&mut layer_pool);
            single.push(i);
            out.push(single);
        }
    }
    // Leftover pooled inner vecs drop here; `out` (and `edges`) carry the
    // reusable capacity into the next call.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labelled(label: &'static str) -> SystemOrder {
        SystemOrder::new().label(label)
    }

    #[test]
    fn unconstrained_systems_keep_registration_order() {
        let orders = vec![SystemOrder::new(); 4];
        assert_eq!(resolve_system_order(&orders).unwrap(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn after_and_before_move_systems() {
        let orders = vec![
            labelled("a").after("c"),
            labelled("b"),
            labelled("c"),
            labelled("d").before("b"),
        ];
        let order = resolve_system_order(&orders).unwrap();
        let pos = |i: usize| order.iter().position(|&x| x == i).unwrap();
        assert!(pos(2) < pos(0), "c before a");
        assert!(pos(3) < pos(1), "d before b");
    }

    #[test]
    fn unknown_labels_are_ignored() {
        let orders = vec![labelled("a").after("missing"), labelled("b")];
        assert_eq!(resolve_system_order(&orders).unwrap(), vec![0, 1]);
    }

    #[test]
    fn cycles_are_reported() {
        let orders = vec![labelled("a").after("b"), labelled("b").after("a")];
        let err = resolve_system_order(&orders).unwrap_err();
        assert_eq!(err.involved, vec!["a".to_string(), "b".to_string()]);
        assert!(err.to_string().contains("cycle"));
    }

    #[test]
    fn access_compatible_disjoint_writes() {
        let a = SystemMeta::default().writes(&[TypeId::of::<u32>()]);
        let b = SystemMeta::default().writes(&[TypeId::of::<i32>()]);
        assert!(access_compatible(&a, &b));
    }

    #[test]
    fn access_compatible_rejects_write_write_overlap() {
        let a = SystemMeta::default().writes(&[TypeId::of::<u32>()]);
        let b = SystemMeta::default().writes(&[TypeId::of::<u32>()]);
        assert!(!access_compatible(&a, &b));
    }

    #[test]
    fn access_compatible_rejects_write_read_overlap() {
        let writer = SystemMeta::default().writes(&[TypeId::of::<u32>()]);
        let reader = SystemMeta::default().reads(&[TypeId::of::<u32>()]);
        assert!(!access_compatible(&writer, &reader));
    }

    #[test]
    fn parallel_layers_orders_conflicts() {
        let metas = vec![
            SystemMeta::default()
                .writes(&[TypeId::of::<u32>()])
                .parallel(true),
            SystemMeta::default()
                .writes(&[TypeId::of::<u32>()])
                .parallel(true),
            SystemMeta::default()
                .writes(&[TypeId::of::<i32>()])
                .parallel(true),
        ];
        let layers = parallel_layers(&metas);
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0], vec![0, 2]);
        assert_eq!(layers[1], vec![1]);
    }

    #[test]
    fn parallel_layers_independent_systems_single_layer() {
        let metas = vec![
            SystemMeta::default()
                .writes(&[TypeId::of::<u32>()])
                .parallel(true),
            SystemMeta::default()
                .writes(&[TypeId::of::<i32>()])
                .parallel(true),
            SystemMeta::default()
                .writes(&[TypeId::of::<f32>()])
                .parallel(true),
        ];
        let layers = parallel_layers(&metas);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].len(), 3);
    }

    #[test]
    fn parallel_layers_reader_waits_for_writer() {
        let metas = vec![
            SystemMeta::default()
                .writes(&[TypeId::of::<u32>()])
                .parallel(true),
            SystemMeta::default()
                .writes(&[TypeId::of::<i32>()])
                .parallel(true),
            SystemMeta::default()
                .reads(&[TypeId::of::<u32>()])
                .parallel(true),
        ];
        let layers = parallel_layers(&metas);
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0], vec![0, 1]);
        assert_eq!(layers[1], vec![2]);
    }
}
