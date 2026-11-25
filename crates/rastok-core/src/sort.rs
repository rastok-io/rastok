//! Stable ordering without a firmware copy of the large sort for each row type.
use alloc::vec::Vec;
use core::cmp::Ordering;

pub(crate) fn by<T>(rows: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    // Short tables (ports, routes in a transaction) need no scratch allocation.
    if rows.len() <= 16 {
        for i in 1..rows.len() {
            let mut j = i;
            while j > 0 && compare(&rows[j - 1], &rows[j]).is_gt() {
                rows.swap(j - 1, j);
                j -= 1;
            }
        }
        return;
    }
    if rows.is_sorted_by(|a, b| compare(a, b).is_le()) {
        return;
    }

    let mut order = permutation(rows.len(), &mut |i, j| compare(&rows[i], &rows[j]));
    // order[destination] is the original source. Carry its row around each
    // cycle with swaps; a fixed point marks a destination already visited.
    for start in 0..order.len() {
        let mut at = start;
        loop {
            let next = core::mem::replace(&mut order[at], at);
            if next == start {
                break;
            }
            rows.swap(at, next);
            at = next;
        }
    }
}

pub(crate) fn by_key<T, K: Ord>(rows: &mut [T], mut key: impl FnMut(&T) -> K) {
    by(rows, |a, b| key(a).cmp(&key(b)));
}

// Keep this one body even under LTO. The original position breaks ties,
// so the in-place index sort is stable for the rows without cloning them.
#[inline(never)]
fn permutation(len: usize, compare: &mut dyn FnMut(usize, usize) -> Ordering) -> Vec<usize> {
    let mut order: Vec<_> = (0..len).collect();
    order.sort_unstable_by(|&a, &b| compare(a, b).then_with(|| a.cmp(&b)));
    order
}

#[cfg(test)]
mod tests;
