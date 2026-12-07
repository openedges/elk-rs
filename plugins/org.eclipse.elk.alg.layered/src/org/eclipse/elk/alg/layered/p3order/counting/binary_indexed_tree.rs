#[derive(Clone, Debug)]
pub struct BinaryIndexedTree {
    binary_sums: Vec<i32>,
    nums_per_index: Vec<i32>,
    size: i32,
    max_num: usize,
    /// End with Java's failure for an index outside the tree instead of ignoring it. See
    /// [`BinaryIndexedTree::set_fail_outside_tree`].
    fail_outside_tree: bool,
}

/// Java ends with an `ArrayIndexOutOfBoundsException` in `BinaryIndexedTree` here.
pub(crate) const POSITION_OUTSIDE_TREE_MESSAGE: &str =
    "org.eclipse.elk.core.UnsupportedGraphException: The crossing counter has no position for \
     the port at the other end of an edge. The port is not on the side of its node that faces \
     the edge, as with a port that has incoming and outgoing edges on a node with free port \
     sides.";

#[cold]
#[inline(never)]
fn fail_outside_tree() -> ! {
    panic!("{}", POSITION_OUTSIDE_TREE_MESSAGE);
}

impl BinaryIndexedTree {
    pub fn new(max_num: usize) -> Self {
        BinaryIndexedTree {
            binary_sums: vec![0; max_num + 1],
            nums_per_index: vec![0; max_num],
            size: 0,
            max_num,
            fail_outside_tree: false,
        }
    }

    /// Java indexes its arrays with every position it is given and ends with an
    /// `ArrayIndexOutOfBoundsException` for one outside the tree. Only a position that a count
    /// did not write itself can be outside the tree
    /// (`CrossMinSnapshot::reads_stale_port_positions`), and only a counter that keeps the
    /// positions exactly as Java does can tell when Java fails, so the failure is opt-in.
    pub fn set_fail_outside_tree(&mut self, fail: bool) {
        self.fail_outside_tree = fail;
    }

    #[inline]
    pub fn add(&mut self, index: usize) {
        self.size += 1;
        if index >= self.nums_per_index.len() {
            if self.fail_outside_tree {
                fail_outside_tree();
            }
            return;
        }
        self.nums_per_index[index] += 1;
        let mut i = index + 1;
        let len = self.binary_sums.len();
        while i < len {
            self.binary_sums[i] += 1;
            let lowbit = i & i.wrapping_neg();
            i += lowbit;
        }
    }

    /// Fast add when `remove_all` is never used (pure bipartite between-layer counting).
    #[inline]
    pub fn add_sum_only(&mut self, index: usize) {
        let mut i = index + 1;
        let len = self.binary_sums.len();
        while i < len {
            self.binary_sums[i] += 1;
            let lowbit = i & i.wrapping_neg();
            i += lowbit;
        }
    }

    #[inline]
    pub fn rank(&self, index: usize) -> i32 {
        if self.fail_outside_tree && index >= self.binary_sums.len() {
            fail_outside_tree();
        }
        let mut i = index.min(self.binary_sums.len().saturating_sub(1));
        let mut sum = 0;
        while i > 0 {
            sum += self.binary_sums[i];
            let lowbit = i & i.wrapping_neg();
            i -= lowbit;
        }
        sum
    }

    #[inline]
    pub fn size(&self) -> i32 {
        self.size
    }

    #[inline]
    pub fn remove_all(&mut self, index: usize) {
        if index >= self.nums_per_index.len() {
            if self.fail_outside_tree {
                fail_outside_tree();
            }
            return;
        }
        let num_entries = self.nums_per_index[index];
        if num_entries == 0 {
            return;
        }
        self.nums_per_index[index] = 0;
        self.size -= num_entries;
        let mut i = index + 1;
        let len = self.binary_sums.len();
        while i < len {
            self.binary_sums[i] -= num_entries;
            let lowbit = i & i.wrapping_neg();
            i += lowbit;
        }
    }

    /// Reset to a new size, reusing existing heap allocation when capacity suffices.
    #[inline]
    pub fn reset(&mut self, max_num: usize) {
        self.max_num = max_num;
        let sums_len = max_num + 1;
        self.binary_sums.truncate(sums_len);
        self.binary_sums.resize(sums_len, 0);
        self.binary_sums.fill(0);
        self.nums_per_index.truncate(max_num);
        self.nums_per_index.resize(max_num, 0);
        self.nums_per_index.fill(0);
        self.size = 0;
    }

    /// Reset only `binary_sums` for pure bipartite mode (never uses `nums_per_index`).
    #[inline]
    pub fn reset_sums_only(&mut self, max_num: usize) {
        self.max_num = max_num;
        let sums_len = max_num + 1;
        self.binary_sums.truncate(sums_len);
        self.binary_sums.resize(sums_len, 0);
        self.binary_sums.fill(0);
        self.size = 0;
    }

    #[inline]
    pub fn clear(&mut self) {
        self.binary_sums.fill(0);
        self.nums_per_index.fill(0);
        self.size = 0;
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }
}
