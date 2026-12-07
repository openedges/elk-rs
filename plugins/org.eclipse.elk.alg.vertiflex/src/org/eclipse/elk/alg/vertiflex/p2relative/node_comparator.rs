use std::cmp::Ordering;

use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef;

use crate::org::eclipse::elk::alg::vertiflex::internal_properties::InternalProperties;

pub struct NodeComparator {
    invert: bool,
}

impl NodeComparator {
    pub fn new(invert: bool) -> Self {
        NodeComparator { invert }
    }

    pub fn compare(&self, a: &ElkNodeRef, b: &ElkNodeRef) -> Ordering {
        let ay = node_y(a);
        let by = node_y(b);
        let mut cmp = if self.invert {
            double_compare(by, ay)
        } else {
            double_compare(ay, by)
        };

        if cmp == Ordering::Equal {
            let am = node_model_order(a);
            let bm = node_model_order(b);
            cmp = am.cmp(&bm);
        }
        cmp
    }
}

/// Java: `Double.compare`.
fn double_compare(a: f64, b: f64) -> Ordering {
    if a < b {
        Ordering::Less
    } else if a > b {
        Ordering::Greater
    } else {
        // Double.doubleToLongBits: every NaN is the same value and greater than all others,
        // -0.0 is less than 0.0
        let bits = |value: f64| {
            if value.is_nan() {
                f64::NAN.to_bits() as i64
            } else {
                value.to_bits() as i64
            }
        };
        bits(a).cmp(&bits(b))
    }
}

/// Java unboxes `node.getProperty(InternalProperties.NODE_MODEL_ORDER)`. The layout provider
/// sets the property for the children of the graph only; for any other node the value is
/// `null` and Java ends with a `NullPointerException`.
pub(crate) fn node_model_order(node: &ElkNodeRef) -> i32 {
    match node_get_property(node, InternalProperties::NODE_MODEL_ORDER) {
        Some(order) => order,
        None => panic!(
            "org.eclipse.elk.core.UnsupportedGraphException: An edge of the tree ends at a node \
             that is not a child of the graph, VertiFlex only supports edges between the \
             children of the graph."
        ),
    }
}

fn node_y(node: &ElkNodeRef) -> f64 {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().y()
}

fn node_get_property<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &Property<T>,
) -> Option<T> {
    let mut node_mut = node.borrow_mut();
    let props = node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut();
    props.get_property(property)
}
