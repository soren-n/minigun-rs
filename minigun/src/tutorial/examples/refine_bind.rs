//! Refining generators with `bind`: directed graphs of a drawn size.

use std::collections::BTreeMap;

use minigun::generate::{Generator, bools, bounded_vecs, int_range};
use minigun::{Spec, prop};

/// A directed graph: each node's edges, as the nodes they point at.
type Graph = BTreeMap<usize, Vec<usize>>;

fn sized_directed_graph(size: usize) -> Generator<Graph> {
    // Node `src` has an edge to `dst` where `matrix[src][dst]`.
    let graph = |matrix: Vec<Vec<bool>>| -> Graph {
        matrix
            .into_iter()
            .enumerate()
            .map(|(src, row)| {
                let edges = row
                    .into_iter()
                    .enumerate()
                    .filter_map(|(dst, edge)| edge.then_some(dst))
                    .collect();
                (src, edges)
            })
            .collect()
    };
    let row = bounded_vecs(size, size, bools());
    bounded_vecs(size, size, row).map(graph)
}

fn directed_graph() -> Generator<Graph> {
    int_range(0, 20).bind(sized_directed_graph)
}

#[prop(
    "Every edge of a directed graph points at a node of the graph",
    graph = directed_graph()
)]
fn edges_are_nodes(graph: Graph) -> bool {
    graph.values().flatten().all(|dst| graph.contains_key(dst))
}

pub fn spec() -> Spec {
    edges_are_nodes()
}

fn main() {
    minigun::check(spec());
}
