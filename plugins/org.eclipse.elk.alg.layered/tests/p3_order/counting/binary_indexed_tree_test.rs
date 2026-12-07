use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::p3order::counting::BinaryIndexedTree;

#[test]
fn sum_before() {
    let mut ft = BinaryIndexedTree::new(5);
    ft.add(1);
    ft.add(2);
    ft.add(1);

    assert_eq!(ft.rank(1), 0);
    assert_eq!(ft.rank(2), 2);
}

#[test]
fn size() {
    let mut ft = BinaryIndexedTree::new(5);
    ft.add(2);
    ft.add(1);
    ft.add(1);

    assert_eq!(ft.size(), 3);
}

#[test]
fn remove_all() {
    let mut ft = BinaryIndexedTree::new(5);
    ft.add(0);
    ft.add(2);
    ft.add(1);
    ft.add(1);

    ft.remove_all(1);

    assert_eq!(ft.size(), 2);
    assert_eq!(ft.rank(2), 1);

    ft.remove_all(1);

    assert_eq!(ft.size(), 2);
    assert_eq!(ft.rank(2), 1);
}

#[test]
fn rank_with_out_of_bounds_index_returns_prefix_sum_up_to_max() {
    let mut ft = BinaryIndexedTree::new(2);
    ft.add(0);
    ft.add(1);
    ft.add(1);

    assert_eq!(ft.rank(usize::MAX), 3);
}

/// Java indexes its arrays with every position it is given. A counter that keeps the port
/// positions as Java does fails where Java ends with an `ArrayIndexOutOfBoundsException`.
#[test]
fn position_outside_tree_fails_when_asked_to() {
    fn fails(job: impl FnOnce(&mut BinaryIndexedTree) + std::panic::UnwindSafe) -> bool {
        std::panic::catch_unwind(move || {
            let mut tree = BinaryIndexedTree::new(2);
            tree.set_fail_outside_tree(true);
            job(&mut tree);
        })
        .is_err()
    }

    assert!(fails(|tree| tree.add(2)));
    assert!(fails(|tree| tree.remove_all(2)));
    assert!(fails(|tree| {
        tree.rank(3);
    }));
    // `binarySums` has one element more than there are positions.
    assert!(!fails(|tree| {
        tree.add(1);
        assert_eq!(tree.rank(2), 1);
        tree.remove_all(1);
    }));
}

#[test]
fn position_outside_tree_is_ignored_by_default() {
    let mut tree = BinaryIndexedTree::new(2);
    tree.add(0);
    tree.add(5);
    tree.remove_all(5);
    assert_eq!(tree.rank(7), 1);
}
