use super::by;
use alloc::vec::Vec;

#[test]
fn equal_keys_keep_input_order_across_permutation_cycles() {
    for len in [0, 1, 2, 7, 16, 17, 33, 257, 4096] {
        let mut rows: Vec<_> = (0..len).map(|i| (i * 37 % 13, i)).collect();
        let mut expected = rows.clone();
        expected.sort_by_key(|row| row.0);
        by(&mut rows, |a, b| a.0.cmp(&b.0));
        assert_eq!(rows, expected);
    }
}

#[test]
fn a_large_unsorted_table_does_not_take_quadratic_comparisons() {
    const N: usize = 4096;
    let mut values: Vec<_> = (0..N).map(|i| i * 1543 % N).collect();
    let mut comparisons = 0;
    by(&mut values, |a, b| {
        comparisons += 1;
        a.cmp(b)
    });
    assert!(values.into_iter().eq(0..N));
    let limit = 4 * N * N.ilog2() as usize;
    assert!(
        comparisons <= limit,
        "{comparisons} comparisons, limit {limit}"
    );
}
