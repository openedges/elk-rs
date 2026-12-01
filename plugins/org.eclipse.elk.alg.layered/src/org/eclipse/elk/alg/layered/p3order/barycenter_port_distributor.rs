use std::sync::Arc;

use crate::org::eclipse::elk::alg::layered::graph::{ArenaSync, LNodeRef};
use crate::org::eclipse::elk::alg::layered::options::PortType;
use crate::org::eclipse::elk::alg::layered::p3order::abstract_barycenter_port_distributor::AbstractBarycenterPortDistributor;
use crate::org::eclipse::elk::alg::layered::p3order::counting::IInitializable;
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;
use crate::org::eclipse::elk::alg::layered::p3order::layer_total_port_distributor::LayerTotalPortDistributor;
use crate::org::eclipse::elk::alg::layered::p3order::node_relative_port_distributor::NodeRelativePortDistributor;

pub trait BarycenterPortDistributor: IInitializable + Send {
    fn calculate_port_ranks(&mut self, layer: &[LNodeRef], port_type: PortType);
    fn calculate_port_ranks_indexed(
        &mut self,
        layer: &[LNodeRef],
        _indices: &[u32],
        port_type: PortType,
    ) {
        self.calculate_port_ranks(layer, port_type);
    }
    fn port_ranks(&self) -> Vec<f64>;
    fn copy_port_ranks_into(&self, dst: &mut Vec<f64>) {
        let ranks = self.port_ranks();
        dst.clear();
        dst.extend_from_slice(&ranks);
    }
    fn set_snapshot(&mut self, _snapshot: Arc<CrossMinSnapshot>) {}
    fn set_arena_sync(&mut self, _sync: Arc<ArenaSync>) {}
}

impl BarycenterPortDistributor for AbstractBarycenterPortDistributor {
    fn calculate_port_ranks(&mut self, layer: &[LNodeRef], port_type: PortType) {
        AbstractBarycenterPortDistributor::calculate_port_ranks(self, layer, port_type);
    }

    fn calculate_port_ranks_indexed(
        &mut self,
        layer: &[LNodeRef],
        indices: &[u32],
        port_type: PortType,
    ) {
        self.calculate_indexed_ranks(layer, indices, port_type);
    }

    fn port_ranks(&self) -> Vec<f64> {
        self.port_ranks().clone()
    }

    fn copy_port_ranks_into(&self, dst: &mut Vec<f64>) {
        dst.clear();
        dst.extend_from_slice(self.port_ranks());
    }

    fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        self.snapshot = Some(snapshot);
    }

    fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        self.arena_sync = Some(sync);
    }
}

impl BarycenterPortDistributor for NodeRelativePortDistributor {
    fn calculate_port_ranks(&mut self, layer: &[LNodeRef], port_type: PortType) {
        NodeRelativePortDistributor::calculate_port_ranks(self, layer, port_type);
    }

    fn calculate_port_ranks_indexed(
        &mut self,
        layer: &[LNodeRef],
        indices: &[u32],
        port_type: PortType,
    ) {
        self.inner.calculate_indexed_ranks(layer, indices, port_type);
    }

    fn port_ranks(&self) -> Vec<f64> {
        self.port_ranks().clone()
    }

    fn copy_port_ranks_into(&self, dst: &mut Vec<f64>) {
        dst.clear();
        dst.extend_from_slice(self.port_ranks());
    }

    fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        self.inner.snapshot = Some(snapshot);
    }

    fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        self.inner.arena_sync = Some(sync);
    }
}

impl BarycenterPortDistributor for LayerTotalPortDistributor {
    fn calculate_port_ranks(&mut self, layer: &[LNodeRef], port_type: PortType) {
        LayerTotalPortDistributor::calculate_port_ranks(self, layer, port_type);
    }

    fn calculate_port_ranks_indexed(
        &mut self,
        layer: &[LNodeRef],
        indices: &[u32],
        port_type: PortType,
    ) {
        self.inner.calculate_indexed_ranks(layer, indices, port_type);
    }

    fn port_ranks(&self) -> Vec<f64> {
        self.port_ranks().clone()
    }

    fn copy_port_ranks_into(&self, dst: &mut Vec<f64>) {
        dst.clear();
        dst.extend_from_slice(self.port_ranks());
    }

    fn set_snapshot(&mut self, snapshot: Arc<CrossMinSnapshot>) {
        self.inner.snapshot = Some(snapshot);
    }

    fn set_arena_sync(&mut self, sync: Arc<ArenaSync>) {
        self.inner.arena_sync = Some(sync);
    }
}
