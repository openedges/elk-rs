use org_eclipse_elk_core::org::eclipse::elk::core::options::Direction;

use super::{CGroupRef, CNodeRef};

pub trait ILockFunction {
    fn is_locked(&self, node: &CNodeRef, direction: Direction) -> bool;

    /// Whether the group keeps its position, for a lock function that decides this itself.
    /// `None` leaves it to the nodes of the group: the group is locked if one of them is.
    fn is_group_locked(&self, _group: &CGroupRef, _direction: Direction) -> Option<bool> {
        None
    }
}

impl<F> ILockFunction for F
where
    F: Fn(&CNodeRef, Direction) -> bool,
{
    fn is_locked(&self, node: &CNodeRef, direction: Direction) -> bool {
        self(node, direction)
    }
}
