use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree<T> {
    pub node: T,
    pub children: Vec<Tree<T>>,
}

impl<T> Tree<T> {
    pub fn new(node: T) -> Self {
        Tree {
            node,
            children: Vec::new(),
        }
    }
}

// A deep tree drops with a loop, not one call per level.
impl<T> Drop for Tree<T> {
    fn drop(&mut self) {
        let mut subtrees = std::mem::take(&mut self.children);
        while let Some(mut subtree) = subtrees.pop() {
            subtrees.append(&mut subtree.children);
        }
    }
}

impl<T: Clone + PartialEq> Tree<T> {
    pub fn add_child_to(&mut self, parent: &T, child: T) -> bool {
        if &self.node == parent {
            self.children.push(Tree::new(child));
            return true;
        }
        for subtree in &mut self.children {
            if ensure_sufficient_stack(|| subtree.add_child_to(parent, child.clone())) {
                return true;
            }
        }
        false
    }
}
