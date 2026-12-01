use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::MapPropertyHolder;
use org_eclipse_elk_graph::org::eclipse::elk::graph::ElkGraphElementRef;

use crate::org::eclipse::elk::core::options::{CoreOptions, PortLabelPlacement, SizeOptions};
use crate::org::eclipse::elk::core::util::IGraphElementVisitor;

pub struct DeprecatedLayoutOptionReplacer;

impl DeprecatedLayoutOptionReplacer {
    pub fn new() -> Self {
        DeprecatedLayoutOptionReplacer
    }
}

impl Default for DeprecatedLayoutOptionReplacer {
    fn default() -> Self {
        Self::new()
    }
}

impl IGraphElementVisitor for DeprecatedLayoutOptionReplacer {
    fn visit(&mut self, element: &ElkGraphElementRef) {
        with_properties_mut(element, |props| {
            if props.is_empty() {
                return;
            }

            // Replace PORT_LABELS_NEXT_TO_PORT_IF_POSSIBLE with PortLabelPlacement::NextToPortIfPossible.
            if props.has_property(CoreOptions::PORT_LABELS_NEXT_TO_PORT_IF_POSSIBLE) {
                let mut placement = props
                    .get_property(CoreOptions::PORT_LABELS_PLACEMENT)
                    .unwrap_or_else(PortLabelPlacement::outside);
                placement.insert(PortLabelPlacement::NextToPortIfPossible);
                props.set_property(CoreOptions::PORT_LABELS_PLACEMENT, Some(placement));
                props.set_property(CoreOptions::PORT_LABELS_NEXT_TO_PORT_IF_POSSIBLE, None);
            }

            // Move SizeOptions::SpaceEfficientPortLabels to PortLabelPlacement::SpaceEfficient.
            if props.has_property(CoreOptions::NODE_SIZE_OPTIONS) {
                if let Some(mut size_options_value) =
                    props.get_property(CoreOptions::NODE_SIZE_OPTIONS)
                {
                    if size_options_value.contains(&SizeOptions::SpaceEfficientPortLabels) {
                        size_options_value.remove(&SizeOptions::SpaceEfficientPortLabels);
                        props.set_property(
                            CoreOptions::NODE_SIZE_OPTIONS,
                            Some(size_options_value),
                        );

                        let mut placement = props
                            .get_property(CoreOptions::PORT_LABELS_PLACEMENT)
                            .unwrap_or_else(PortLabelPlacement::outside);
                        placement.insert(PortLabelPlacement::SpaceEfficient);
                        props.set_property(CoreOptions::PORT_LABELS_PLACEMENT, Some(placement));
                    }
                }
            }
        });
    }
}

fn with_properties_mut<R>(
    element: &ElkGraphElementRef,
    f: impl FnOnce(&mut MapPropertyHolder) -> R,
) -> R {
    match element {
        ElkGraphElementRef::Node(node) => {
            let mut node_mut = node.borrow_mut();
            let props = node_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut();
            f(props)
        }
        ElkGraphElementRef::Edge(edge) => {
            let mut edge_mut = edge.borrow_mut();
            let props = edge_mut.element().properties_mut();
            f(props)
        }
        ElkGraphElementRef::Port(port) => {
            let mut port_mut = port.borrow_mut();
            let props = port_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut();
            f(props)
        }
        ElkGraphElementRef::Label(label) => {
            let mut label_mut = label.borrow_mut();
            let props = label_mut.shape().graph_element().properties_mut();
            f(props)
        }
    }
}
