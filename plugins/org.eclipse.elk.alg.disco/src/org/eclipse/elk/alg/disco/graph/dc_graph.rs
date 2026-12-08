use std::sync::Arc;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::MapPropertyHolder;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

use super::{DCComponent, DCComponentRef, DCComponentWeak, DCElementRef};

#[derive(Clone)]
pub struct DCGraph {
    properties: MapPropertyHolder,
    components: Vec<DCComponentRef>,
    dimensions: KVector,
    inset: f64,
}

// The graph of a node is a property of the node, and the components of the graph (also through
// the properties of the graph) hold the graphs of the nodes below: for a deep hierarchy, one drop
// per level. Drop them on a stack with room for them.
impl Drop for DCGraph {
    fn drop(&mut self) {
        let components = std::mem::take(&mut self.components);
        let properties = std::mem::take(&mut self.properties);
        ensure_sufficient_stack(move || drop((components, properties)));
    }
}

impl DCGraph {
    pub fn new(components: Vec<Vec<DCElementRef>>, inset: f64) -> Self {
        let mut graph_components: Vec<DCComponentRef> = Vec::new();
        for elements in components {
            let component = Arc::new(Mutex::new(DCComponent::new()));
            let weak: DCComponentWeak = Arc::downgrade(&component);
            for elem in elements {
                {
                    let mut elem_guard = elem.lock();
                    elem_guard.set_component(weak.clone());
                }
                {
                    let mut comp_guard = component.lock();
                    comp_guard.add_element(elem.clone());
                }
            }
            graph_components.push(component);
        }

        DCGraph {
            properties: MapPropertyHolder::new(),
            components: graph_components,
            dimensions: KVector::new(),
            inset,
        }
    }

    pub fn components(&self) -> &Vec<DCComponentRef> {
        &self.components
    }

    pub fn get_dimensions(&self) -> KVector {
        self.dimensions
    }

    pub fn set_dimensions(&mut self, dimensions: KVector) {
        self.dimensions = dimensions;
    }

    pub fn get_inset(&self) -> f64 {
        self.inset
    }

    pub fn properties(&self) -> &MapPropertyHolder {
        &self.properties
    }

    pub fn properties_mut(&mut self) -> &mut MapPropertyHolder {
        &mut self.properties
    }

    pub fn copy_properties(&mut self, other: &MapPropertyHolder) {
        self.properties.copy_properties(other);
    }
}
