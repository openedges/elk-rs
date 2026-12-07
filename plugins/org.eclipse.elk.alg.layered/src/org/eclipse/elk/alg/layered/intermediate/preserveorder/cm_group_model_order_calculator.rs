use std::sync::Arc;

use crate::org::eclipse::elk::alg::layered::graph::{LGraph, LNodeRef};
use crate::org::eclipse::elk::alg::layered::options::{
    GroupOrderStrategy, InternalProperties, LayeredOptions,
};

/// The options of a graph that the model order comparisons read.
///
/// Java reads them from the graph in every comparison. They do not change while the graph is
/// sorted, so they are read once, from a graph that the caller holds: a processor runs with its
/// graph locked, so a comparison could not read them from it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelOrderGraphOptions {
    /// `MAX_MODEL_ORDER_NODES`, the offset of the group model order of a node.
    pub max_model_order_nodes: i32,
    /// `considerModelOrder.groupModelOrder.cmEnforcedGroupOrders` if
    /// `cmGroupOrderStrategy` is `ENFORCED`, `None` otherwise.
    pub enforced_group_orders: Option<Arc<[i32]>>,
}

impl ModelOrderGraphOptions {
    pub fn of(graph: &LGraph) -> Self {
        let enforce_group_model_order = graph
            .get_property(LayeredOptions::GROUP_MODEL_ORDER_CM_GROUP_ORDER_STRATEGY)
            .unwrap_or(GroupOrderStrategy::OnlyWithinGroup)
            == GroupOrderStrategy::Enforced;
        ModelOrderGraphOptions {
            max_model_order_nodes: graph
                .get_property(InternalProperties::MAX_MODEL_ORDER_NODES)
                .unwrap_or(0),
            enforced_group_orders: enforce_group_model_order.then(|| {
                graph
                    .get_property(LayeredOptions::GROUP_MODEL_ORDER_CM_ENFORCED_GROUP_ORDERS)
                    .unwrap_or_default()
                    .into()
            }),
        }
    }
}

pub struct CMGroupModelOrderCalculator;

impl CMGroupModelOrderCalculator {
    /// Java `calculateModelOrderOrGroupModelOrder` with the options of the graph `parent`.
    pub fn calculate_model_order_or_group_model_order(
        element: &LNodeRef,
        other: &LNodeRef,
        options: &ModelOrderGraphOptions,
        offset: i32,
    ) -> i32 {
        let element_model_order = element.lock().get_property(InternalProperties::MODEL_ORDER);
        let Some(element_model_order) = element_model_order else {
            return -1;
        };

        if let Some(enforced_orders) = &options.enforced_group_orders {
            let element_group_id = element
                .lock()
                .get_property(LayeredOptions::GROUP_MODEL_ORDER_CROSSING_MINIMIZATION_ID)
                .unwrap_or(0);
            let other_group_id = other
                .lock()
                .get_property(LayeredOptions::GROUP_MODEL_ORDER_CROSSING_MINIMIZATION_ID)
                .unwrap_or(0);
            if enforced_orders.contains(&element_group_id)
                && enforced_orders.contains(&other_group_id)
            {
                // Java `int` arithmetic.
                return offset
                    .wrapping_mul(element_group_id)
                    .wrapping_add(element_model_order);
            }
        }

        element_model_order
    }
}
