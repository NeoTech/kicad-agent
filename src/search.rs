//! Shortest way with costs (A*), for wires on a sheet and tracks on a board.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// `near(state, out)` lists the next states with their costs; `rest(state)` is a lower limit of the way that is left.
pub fn way(
    states: usize,
    starts: &[usize],
    is_goal: impl Fn(usize) -> bool,
    rest: impl Fn(usize) -> u32,
    mut near: impl FnMut(usize, &mut Vec<(usize, u32)>),
) -> Option<Vec<usize>> {
    let mut cost = vec![u32::MAX; states];
    let mut from = vec![u32::MAX; states];
    let mut open = BinaryHeap::new();
    for &s in starts {
        cost[s] = 0;
        open.push(Reverse((rest(s), s)));
    }
    let mut next = Vec::new();
    while let Some(Reverse((sum, s))) = open.pop() {
        if is_goal(s) {
            let mut path = vec![s];
            let mut at = s;
            while from[at] != u32::MAX {
                at = from[at] as usize;
                path.push(at);
            }
            path.reverse();
            return Some(path);
        }
        if sum > cost[s].saturating_add(rest(s)) {
            continue;
        }
        next.clear();
        near(s, &mut next);
        for &(n, c) in &next {
            let c = cost[s] + c;
            if c < cost[n] {
                cost[n] = c;
                from[n] = s as u32;
                open.push(Reverse((c + rest(n), n)));
            }
        }
    }
    None
}
