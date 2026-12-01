//! Bottom-up layout of independent planes of a private ElkGraph. The original
//! graph and every transformer's origin store stay on the calling thread.
//!
//! Uses a lazy, bounded persistent OS worker pool (`OnceLock<PersistentPool>`)
//! with session-scoped `ElkLayered` instances so repeated hierarchical layouts
//! pay zero per-call thread creation/teardown cost and retain zero per-request
//! allocations after `try_layout` returns.
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;

use org_eclipse_elk_core::org::eclipse::elk::core::abstract_layout_provider::AbstractLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutAlgorithmData;
use org_eclipse_elk_core::org::eclipse::elk::core::options::{CoreOptions, HierarchyHandling};
use org_eclipse_elk_core::org::eclipse::elk::core::util::InstancePool;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{ElkUtil, IGraphElementVisitor};
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::{
    MapPropertyHolder, PropertyValue,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkGraphElementRef, ElkNodeRef};

use super::elk_layered::ElkLayered;
use super::graph::transform::{ElkGraphTransformer, IGraphTransformer};
use super::graph::LGraphRef;
use super::layered_layout_provider::apply_layered_algorithm_defaults;

const MAX_THREADS: usize = 8;
static ACTIVE_HELPERS: AtomicUsize = AtomicUsize::new(0);
static PERSISTENT_POOL: OnceLock<PersistentPool> = OnceLock::new();

/// Independent callers share a single process-wide helper allowance. A caller
/// that cannot take a slot continues through the ordinary recursive provider.
struct HelperSlots<'a> {
    active: &'a AtomicUsize,
    count: usize,
}

impl<'a> HelperSlots<'a> {
    fn acquire(active: &'a AtomicUsize, cap: usize, requested: usize) -> Option<Self> {
        let previous = active
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                let spare = cap.saturating_sub(used).min(requested);
                (spare > 0).then_some(used + spare)
            })
            .ok()?;
        Some(Self {
            active,
            count: (cap - previous).min(requested),
        })
    }

    #[cfg(test)]
    fn release_unstarted(&mut self, started: usize) {
        self.active
            .fetch_sub(self.count - started, Ordering::Relaxed);
        self.count = started;
    }
}

impl Drop for HelperSlots<'_> {
    fn drop(&mut self) {
        self.active.fetch_sub(self.count, Ordering::Relaxed);
    }
}

struct Work {
    index: usize,
    graph: LGraphRef,
}

struct SessionQueue {
    pending: VecDeque<Work>,
    closed: bool,
}

struct SessionDone {
    completed: VecDeque<(usize, thread::Result<()>)>,
    active_workers: usize,
}

struct Session {
    queue: Mutex<SessionQueue>,
    queue_cv: Condvar,
    done: Mutex<SessionDone>,
    done_cv: Condvar,
}

impl Session {
    fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(SessionQueue {
                pending: VecDeque::with_capacity(capacity),
                closed: false,
            }),
            queue_cv: Condvar::new(),
            done: Mutex::new(SessionDone {
                completed: VecDeque::with_capacity(capacity),
                active_workers: 0,
            }),
            done_cv: Condvar::new(),
        })
    }

    fn push_work(&self, work: Work) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.pending.push_back(work);
        self.queue_cv.notify_one();
    }

    fn try_pop_completed(&self) -> Option<(usize, thread::Result<()>)> {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        done.completed.pop_front()
    }

    fn wait_pop_completed(&self) -> (usize, thread::Result<()>) {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(item) = done.completed.pop_front() {
                return item;
            }
            done = self.done_cv.wait(done).unwrap_or_else(|e| e.into_inner());
        }
    }
}

struct Dispatch {
    session: Arc<Session>,
    remaining: usize,
}

struct PoolState {
    dispatches: VecDeque<Dispatch>,
}

struct PoolShared {
    state: Mutex<PoolState>,
    cv: Condvar,
}

struct PersistentPool {
    shared: Arc<PoolShared>,
    worker_count: usize,
}

impl PersistentPool {
    fn global() -> &'static Self {
        PERSISTENT_POOL.get_or_init(Self::new)
    }

    fn new() -> Self {
        let cap = thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_THREADS)
            .saturating_sub(1);
        let shared = Arc::new(PoolShared {
            state: Mutex::new(PoolState {
                dispatches: VecDeque::with_capacity(MAX_THREADS),
            }),
            cv: Condvar::new(),
        });
        let mut worker_count = 0;
        for _ in 0..cap {
            let shared_clone = Arc::clone(&shared);
            if thread::Builder::new()
                .name("elk-hier-worker".to_owned())
                .spawn(move || pool_worker_loop(shared_clone))
                .is_err()
            {
                break;
            }
            worker_count += 1;
        }
        Self {
            shared,
            worker_count,
        }
    }

    fn start_session(&self, workers: usize, capacity: usize) -> SessionGuard<'_> {
        debug_assert!(workers > 0);
        let session = Session::new(capacity);
        if workers > 0 {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.dispatches.push_back(Dispatch {
                session: Arc::clone(&session),
                remaining: workers,
            });
            if workers >= self.worker_count {
                self.shared.cv.notify_all();
            } else {
                for _ in 0..workers {
                    self.shared.cv.notify_one();
                }
            }
        }
        SessionGuard {
            pool: self,
            session,
        }
    }
}

/// Guarantees that all workers attached to `session` finish, drop their
/// `ElkLayered` and `LGraphRef` handles, and release their `Arc<Session>`
/// clones before `try_layout` returns or unwinds.
struct SessionGuard<'a> {
    pool: &'a PersistentPool,
    session: Arc<Session>,
}

impl Drop for SessionGuard<'_> {
    fn drop(&mut self) {
        // Step 1: Remove any unclaimed worker dispatches for this session under
        // `pool.state` so no additional worker can attach after this point.
        {
            let mut state = self
                .pool
                .shared
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state
                .dispatches
                .retain(|d| !Arc::ptr_eq(&d.session, &self.session));
        }

        // Step 2: Close the session queue, drop any unstarted jobs on the caller
        // thread, and wake all attached workers.
        let unstarted = {
            let mut q = self
                .session
                .queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            q.closed = true;
            let drained = std::mem::take(&mut q.pending);
            self.session.queue_cv.notify_all();
            drained
        };
        drop(unstarted);

        // Step 3: Wait until every attached worker has dropped its `ElkLayered`
        // and decremented `active_workers`.
        let leftover = {
            let mut done = self.session.done.lock().unwrap_or_else(|e| e.into_inner());
            while done.active_workers > 0 {
                done = self
                    .session
                    .done_cv
                    .wait(done)
                    .unwrap_or_else(|e| e.into_inner());
            }
            std::mem::take(&mut done.completed)
        };
        drop(leftover);

        // Step 4: Wait for workers to complete their final `Arc::drop(&session)`
        // immediately after unlocking `session.done`, ensuring the `Session`
        // allocation itself is freed deterministically on the calling thread.
        while Arc::strong_count(&self.session) > 1 {
            thread::yield_now();
        }
    }
}

fn pool_worker_loop(shared: Arc<PoolShared>) {
    loop {
        let session = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(front) = state.dispatches.front_mut() {
                    let session = Arc::clone(&front.session);
                    front.remaining -= 1;
                    if front.remaining == 0 {
                        state.dispatches.pop_front();
                    }
                    // Lock order invariant: pool.state -> session.done (never reversed).
                    {
                        let mut done = session.done.lock().unwrap_or_else(|e| e.into_inner());
                        done.active_workers += 1;
                    }
                    break session;
                }
                state = shared.cv.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        run_session(&session);
        drop(session);
    }
}

struct WorkerExitGuard<'a>(&'a Session);

impl Drop for WorkerExitGuard<'_> {
    fn drop(&mut self) {
        let mut done = self.0.done.lock().unwrap_or_else(|e| e.into_inner());
        done.active_workers -= 1;
        if done.active_workers == 0 {
            self.0.done_cv.notify_all();
        }
    }
}

fn run_session(session: &Session) {
    // Declared BEFORE `engine` so Rust's reverse drop order guarantees `engine`
    // drops before `active_workers` is decremented — even on an unexpected panic.
    let _exit_guard = WorkerExitGuard(session);
    let mut engine = ElkLayered::new();
    loop {
        let job = {
            let mut q = session.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(work) = q.pending.pop_front() {
                    break Some(work);
                }
                if q.closed {
                    break None;
                }
                q = session.queue_cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let Some(Work { index, graph }) = job else {
            break;
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            engine.do_layout(&graph, None)
        }));
        // Release the worker's LGraphRef clone before signaling completion so
        // the calling thread owns the last reference deterministically.
        drop(graph);
        let failed = result.is_err();
        {
            let mut done = session.done.lock().unwrap_or_else(|e| e.into_inner());
            done.completed.push_back((index, result));
            session.done_cv.notify_one();
        }
        if failed {
            break;
        }
    }
}

struct Independent {
    valid: bool,
    pool: Arc<InstancePool<Box<dyn AbstractLayoutProvider>>>,
}

impl Independent {
    fn same_layered_provider(&self, props: &MapPropertyHolder) -> bool {
        let Some(PropertyValue::Resolved(value)) = props
            .get_all_properties()
            .get(CoreOptions::RESOLVED_ALGORITHM.id())
        else {
            return false;
        };
        value
            .downcast_ref::<LayoutAlgorithmData>()
            .and_then(LayoutAlgorithmData::provider_pool)
            .is_some_and(|pool| Arc::ptr_eq(&self.pool, &pool))
    }

    // Fail closed on custom proxies, callbacks, internal mutable state, and
    // options whose processors or RecursiveGraphLayoutEngine hooks act across
    // hierarchy boundaries (e.g. scaleFactor, noLayout, insideSelfLoops,
    // topdownLayout, interactive/semiInteractive, partitioning).
    fn properties(props: &MapPropertyHolder) -> bool {
        if props.is_empty() {
            return true;
        }
        props.get_all_properties().iter().all(|(id, value)| {
            matches!(value, PropertyValue::Resolved(_))
                && matches!(
                    id.as_str(),
                    "org.eclipse.elk.algorithm"
                        | "org.eclipse.elk.resolvedAlgorithm"
                        | "org.eclipse.elk.hierarchyHandling"
                        | "org.eclipse.elk.direction"
                        | "org.eclipse.elk.randomSeed"
                        | "org.eclipse.elk.padding"
                        | "org.eclipse.elk.aspectRatio"
                        | "org.eclipse.elk.separateConnectedComponents"
                        | "org.eclipse.elk.contentAlignment"
                        | "org.eclipse.elk.portConstraints"
                        | "org.eclipse.elk.port.index"
                        | "org.eclipse.elk.port.side"
                        | "org.eclipse.elk.port.borderOffset"
                        | "org.eclipse.elk.portAlignment.default"
                        | "org.eclipse.elk.portAlignment.north"
                        | "org.eclipse.elk.portAlignment.south"
                        | "org.eclipse.elk.portAlignment.west"
                        | "org.eclipse.elk.portAlignment.east"
                        | "org.eclipse.elk.nodeLabels.placement"
                        | "org.eclipse.elk.portLabels.placement"
                        | "org.eclipse.elk.edgeLabels.placement"
                        | "org.eclipse.elk.nodeSize.constraints"
                        | "org.eclipse.elk.nodeSize.minimum"
                        | "org.eclipse.elk.nodeSize.options"
                        | "org.eclipse.elk.nodeSize.fixedGraphSize"
                        | "org.eclipse.elk.edgeRouting"
                        | "org.eclipse.elk.edge.thickness"
                        | "org.eclipse.elk.spacing.nodeNode"
                        | "org.eclipse.elk.spacing.edgeEdge"
                        | "org.eclipse.elk.spacing.edgeNode"
                        | "org.eclipse.elk.spacing.portPort"
                        | "org.eclipse.elk.spacing.labelNode"
                        | "org.eclipse.elk.spacing.labelPortHorizontal"
                        | "org.eclipse.elk.spacing.labelPortVertical"
                        | "org.eclipse.elk.spacing.labelLabel"
                        | "org.eclipse.elk.spacing.portsSurrounding"
                        | "org.eclipse.elk.spacing.componentComponent"
                        | "org.eclipse.elk.alg.layered.spacing.nodeNodeBetweenLayers"
                        | "org.eclipse.elk.alg.layered.spacing.edgeEdgeBetweenLayers"
                        | "org.eclipse.elk.alg.layered.spacing.edgeNodeBetweenLayers"
                        | "org.eclipse.elk.alg.layered.cycleBreaking.strategy"
                        | "org.eclipse.elk.alg.layered.layering.strategy"
                        | "org.eclipse.elk.alg.layered.layering.layerConstraint"
                        | "org.eclipse.elk.alg.layered.crossingMinimization.strategy"
                        | "org.eclipse.elk.alg.layered.crossingMinimization.greedySwitch.type"
                        | "org.eclipse.elk.alg.layered.nodePlacement.strategy"
                        | "org.eclipse.elk.alg.layered.nodePlacement.bk.fixedAlignment"
                        | "org.eclipse.elk.alg.layered.nodePlacement.bk.edgeStraightening"
                        | "org.eclipse.elk.alg.layered.nodePlacement.favorStraightEdges"
                        | "org.eclipse.elk.alg.layered.thoroughness"
                        | "org.eclipse.elk.alg.layered.mergeEdges"
                        | "org.eclipse.elk.validateGraph"
                        | "org.eclipse.elk.validateOptions"
                )
        })
    }
}

impl IGraphElementVisitor for Independent {
    fn visit(&mut self, element: &ElkGraphElementRef) {
        if !self.valid {
            return;
        }
        self.valid = match element {
            ElkGraphElementRef::Node(node) => {
                let mut node = node.borrow_mut();
                let compound = node.is_hierarchical();
                let props = node.connectable().shape().graph_element().properties();
                Self::properties(props)
                    && (!compound
                        || (props.get_property(CoreOptions::HIERARCHY_HANDLING)
                            != Some(HierarchyHandling::IncludeChildren)
                            && self.same_layered_provider(props)))
            }
            ElkGraphElementRef::Port(port) => Self::properties(
                port.borrow_mut()
                    .connectable()
                    .shape()
                    .graph_element()
                    .properties(),
            ),
            ElkGraphElementRef::Label(label) => {
                Self::properties(label.borrow_mut().shape().graph_element().properties())
            }
            ElkGraphElementRef::Edge(edge) => {
                let mut edge = edge.borrow_mut();
                let Some(owner) = edge.containing_node() else {
                    self.valid = false;
                    return;
                };
                Self::properties(edge.element().properties())
                    && edge.sources_ro().len() == 1
                    && edge.targets_ro().len() == 1
                    && edge
                        .sources_ro()
                        .iter()
                        .chain(edge.targets_ro().iter())
                        .all(|shape| {
                            ElkGraphUtil::connectable_shape_to_node(&shape).is_some_and(|node| {
                                Rc::ptr_eq(&node, &owner)
                                    || node
                                        .borrow()
                                        .parent()
                                        .is_some_and(|parent| Rc::ptr_eq(&parent, &owner))
                            })
                        })
            }
        };
    }
}

type Ready = BinaryHeap<(usize, Reverse<usize>)>;

struct Plane {
    node: ElkNodeRef,
    parent: Option<usize>,
    children: Vec<usize>,
    remaining: usize,
    priority: usize,
    imported: Option<(ElkGraphTransformer, LGraphRef)>,
}

fn collect(
    node: &ElkNodeRef,
    parent: Option<usize>,
    parent_cost: usize,
    planes: &mut Vec<Plane>,
    ready: &mut Ready,
) -> usize {
    let (priority, hierarchical_children) = {
        let mut node_mut = node.borrow_mut();
        // Prioritize the longer estimated dependency paths. Ties use input order.
        let priority = parent_cost + node_mut.children().len() + node_mut.contained_edges().len();
        let hierarchical_children: Vec<ElkNodeRef> = node_mut
            .children()
            .iter()
            .filter(|child| child.borrow().is_hierarchical())
            .cloned()
            .collect();
        (priority, hierarchical_children)
    };
    let index = planes.len();
    planes.push(Plane {
        node: node.clone(),
        parent,
        priority,
        children: vec![],
        remaining: 0,
        imported: None,
    });
    let children: Vec<_> = hierarchical_children
        .iter()
        .map(|child| collect(child, Some(index), priority, planes, ready))
        .collect();
    if children.is_empty() {
        ready.push((priority, Reverse(index)));
    }
    planes[index].remaining = children.len();
    planes[index].children = children;
    index
}

fn prepare(planes: &mut [Plane], index: usize) -> LGraphRef {
    // Every child computation has completed. Apply its results in model order
    // before reading the parent's geometry and ports on this thread.
    for child in std::mem::take(&mut planes[index].children) {
        let (mut transformer, graph) = planes[child].imported.take().unwrap();
        transformer.apply_layout(&graph);
    }
    let plane = &mut planes[index];
    plane
        .node
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(
            CoreOptions::HIERARCHY_HANDLING,
            Some(HierarchyHandling::SeparateChildren),
        );
    apply_layered_algorithm_defaults(&plane.node);
    let mut transformer = ElkGraphTransformer::new();
    let graph = transformer.import_graph(&plane.node);
    plane.imported = Some((transformer, graph.clone()));
    graph
}

pub(super) fn try_layout(root: &ElkNodeRef) -> bool {
    let max_cap = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_THREADS)
        .saturating_sub(1);
    if max_cap == 0
        || ACTIVE_HELPERS.load(Ordering::Relaxed) >= max_cap
        || root.borrow().parent().is_some()
        || super::p3order::random_trace::is_enabled()
    {
        return false;
    }
    let mut planes = Vec::new();
    let mut ready = Ready::new();
    collect(root, None, 0, &mut planes, &mut ready);
    if ready.len() < 2 {
        return false;
    }
    let Some(provider_pool) = root
        .borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .properties()
        .get_property(CoreOptions::RESOLVED_ALGORITHM)
        .and_then(|data| data.provider_pool())
    else {
        return false;
    };
    let mut independent = Independent {
        valid: true,
        pool: provider_pool,
    };
    ElkUtil::apply_visitors(root, &mut [&mut independent]);
    if !independent.valid {
        return false;
    }

    let worker_pool = PersistentPool::global();
    if worker_pool.worker_count == 0 {
        return false;
    }
    let Some(slots) = HelperSlots::acquire(&ACTIVE_HELPERS, worker_pool.worker_count, ready.len())
    else {
        return false;
    };
    let spawned = slots.count;
    // Drop order: `guard` drops BEFORE `slots`, ensuring all workers exit this
    // session and drop `Session` before `ACTIVE_HELPERS` slots are returned.
    let guard = worker_pool.start_session(spawned, planes.len());
    let mut running_on_helpers = 0;
    let mut caller = ElkLayered::new();
    loop {
        // Keep one pre-imported job available while the caller is busy
        // committing completed children or importing their newly ready parent.
        while running_on_helpers < spawned || (running_on_helpers == spawned && ready.len() > 1) {
            let Some((_, Reverse(index))) = ready.pop() else {
                break;
            };
            let graph = prepare(&mut planes, index);
            if index == 0 {
                caller.do_layout(&graph, None);
                let (mut transformer, _) = planes[0].imported.take().unwrap();
                transformer.apply_layout(&graph);
                return true;
            }
            guard.session.push_work(Work { index, graph });
            running_on_helpers += 1;
        }
        // Give newly unblocked parent graphs first choice of a helper. When
        // no completion is waiting and the helpers have a full queue, the
        // caller can execute another independent graph within the same cap.
        let finished = if ready.is_empty() {
            Some(guard.session.wait_pop_completed())
        } else {
            guard.session.try_pop_completed()
        };
        let index = if let Some((index, result)) = finished {
            running_on_helpers -= 1;
            if let Err(panic) = result {
                std::panic::resume_unwind(panic);
            }
            index
        } else {
            let (_, Reverse(index)) = ready.pop().unwrap();
            let graph = prepare(&mut planes, index);
            caller.do_layout(&graph, None);
            index
        };
        let parent = planes[index].parent.unwrap();
        planes[parent].remaining -= 1;
        if planes[parent].remaining == 0 {
            ready.push((planes[parent].priority, Reverse(parent)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use org_eclipse_elk_core::org::eclipse::elk::core::options::CoreOptions;

    #[test]
    fn simultaneous_layouts_respect_helper_budget_and_release_unused_slots() {
        let active = AtomicUsize::new(0);
        let mut first = HelperSlots::acquire(&active, 7, 5).unwrap();
        let second = HelperSlots::acquire(&active, 7, 5).unwrap();
        assert_eq!(second.count, 2);
        assert!(HelperSlots::acquire(&active, 7, 1).is_none());
        first.release_unstarted(3);
        let third = HelperSlots::acquire(&active, 7, 5).unwrap();
        assert_eq!(third.count, 2);
        drop((first, second, third));
        assert_eq!(active.load(Ordering::Relaxed), 0);
        assert!(HelperSlots::acquire(&active, 0, 8).is_none());
    }

    #[test]
    fn allowlist_accepts_safe_local_options_and_rejects_cross_hierarchy_hooks() {
        use super::super::options::{
            CrossingMinimizationStrategy, CycleBreakingStrategy, EdgeStraighteningStrategy,
            FixedAlignment, GreedySwitchType, LayerConstraint, LayeredOptions, LayeringStrategy,
            NodePlacementStrategy,
        };
        use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkMargin;

        let mut safe = MapPropertyHolder::new();
        safe.set_property(CoreOptions::RANDOM_SEED, Some(1));
        safe.set_property(CoreOptions::ASPECT_RATIO, Some(1.6));
        safe.set_property(CoreOptions::SEPARATE_CONNECTED_COMPONENTS, Some(true));
        safe.set_property(CoreOptions::SPACING_EDGE_EDGE, Some(10.0));
        safe.set_property(CoreOptions::SPACING_LABEL_PORT_HORIZONTAL, Some(2.0));
        safe.set_property(CoreOptions::SPACING_LABEL_PORT_VERTICAL, Some(2.0));
        safe.set_property(
            CoreOptions::SPACING_PORTS_SURROUNDING,
            Some(ElkMargin::new()),
        );
        safe.set_property(LayeredOptions::SPACING_NODE_NODE_BETWEEN_LAYERS, Some(20.0));
        safe.set_property(LayeredOptions::SPACING_EDGE_EDGE_BETWEEN_LAYERS, Some(10.0));
        safe.set_property(LayeredOptions::SPACING_EDGE_NODE_BETWEEN_LAYERS, Some(10.0));
        safe.set_property(
            LayeredOptions::CYCLE_BREAKING_STRATEGY,
            Some(CycleBreakingStrategy::Greedy),
        );
        safe.set_property(
            LayeredOptions::LAYERING_STRATEGY,
            Some(LayeringStrategy::NetworkSimplex),
        );
        safe.set_property(
            LayeredOptions::LAYERING_LAYER_CONSTRAINT,
            Some(LayerConstraint::None),
        );
        safe.set_property(
            LayeredOptions::CROSSING_MINIMIZATION_STRATEGY,
            Some(CrossingMinimizationStrategy::LayerSweep),
        );
        safe.set_property(
            LayeredOptions::CROSSING_MINIMIZATION_GREEDY_SWITCH_TYPE,
            Some(GreedySwitchType::TwoSided),
        );
        safe.set_property(
            LayeredOptions::NODE_PLACEMENT_STRATEGY,
            Some(NodePlacementStrategy::BrandesKoepf),
        );
        safe.set_property(
            LayeredOptions::NODE_PLACEMENT_BK_FIXED_ALIGNMENT,
            Some(FixedAlignment::Balanced),
        );
        safe.set_property(
            LayeredOptions::NODE_PLACEMENT_BK_EDGE_STRAIGHTENING,
            Some(EdgeStraighteningStrategy::ImproveStraightness),
        );
        safe.set_property(LayeredOptions::NODE_PLACEMENT_FAVOR_STRAIGHT_EDGES, Some(true));
        safe.set_property(LayeredOptions::THOROUGHNESS, Some(7));
        safe.set_property(LayeredOptions::MERGE_EDGES, Some(false));
        assert!(Independent::properties(&safe));

        let forbidden: [fn(&mut MapPropertyHolder); 4] = [
            |p| {
                p.set_property(CoreOptions::SCALE_FACTOR, Some(2.0));
            },
            |p| {
                p.set_property(CoreOptions::NO_LAYOUT, Some(true));
            },
            |p| {
                p.set_property(CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE, Some(true));
            },
            |p| {
                p.set_property(CoreOptions::TOPDOWN_LAYOUT, Some(true));
            },
        ];
        for setter in forbidden {
            let mut props = MapPropertyHolder::new();
            setter(&mut props);
            assert!(!Independent::properties(&props));
        }
    }

    #[test]
    fn persistent_pool_recovers_after_session_unwind_and_drops_sessions_cleanly() {
        crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
        let pool = PersistentPool::global();
        if pool.worker_count == 0 {
            return;
        }
        // Session 1: dispatch workers and drop guard immediately (unclaimed + claimed cancel).
        {
            let guard = pool.start_session(pool.worker_count.min(2), 4);
            drop(guard);
        }
        // Session 2: push a real empty LGraph and verify completion + deterministic cleanup.
        {
            let guard = pool.start_session(1, 2);
            let graph = crate::org::eclipse::elk::alg::layered::graph::LGraph::new();
            guard.session.push_work(Work {
                index: 1,
                graph: graph.clone(),
            });
            let (idx, res) = guard.session.wait_pop_completed();
            assert_eq!(idx, 1);
            assert!(res.is_ok());
            drop(guard);
            // Only our local `graph` handle remains alive.
            assert_eq!(Arc::strong_count(&graph), 1);
        }
    }
}
