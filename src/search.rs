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
    // One more than the value; 0 is "not seen". Memory of zeros is only taken where the way comes.
    let mut cost = vec![0u32; states];
    let mut from = vec![0u32; states];
    let mut open = BinaryHeap::new();
    for &s in starts {
        cost[s] = 1;
        open.push(Reverse((rest(s), s)));
    }
    let mut next = Vec::new();
    while let Some(Reverse((sum, s))) = open.pop() {
        if is_goal(s) {
            let mut path = vec![s];
            let mut at = s;
            while from[at] != 0 {
                at = from[at] as usize - 1;
                path.push(at);
            }
            path.reverse();
            return Some(path);
        }
        if sum > (cost[s] - 1).saturating_add(rest(s)) {
            continue;
        }
        next.clear();
        near(s, &mut next);
        for &(n, c) in &next {
            let c = cost[s] + c;
            if cost[n] == 0 || c < cost[n] {
                cost[n] = c;
                from[n] = s as u32 + 1;
                open.push(Reverse((c - 1 + rest(n), n)));
            }
        }
    }
    None
}
