//! Bottom-up layout of independent planes of a private ElkGraph. The original
//! graph and every transformer's origin store stay on the calling thread.
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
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
    // options whose processors might communicate across hierarchy boundaries.
    fn properties(props: &MapPropertyHolder) -> bool {
        props.get_all_properties().iter().all(|(id, value)| {
            matches!(value, PropertyValue::Resolved(_))
                && matches!(
                    id.as_str(),
                    "org.eclipse.elk.algorithm"
                        | "org.eclipse.elk.resolvedAlgorithm"
                        | "org.eclipse.elk.hierarchyHandling"
                        | "org.eclipse.elk.direction"
                        | "org.eclipse.elk.portConstraints"
                        | "org.eclipse.elk.port.index"
                        | "org.eclipse.elk.port.side"
                        | "org.eclipse.elk.nodeLabels.placement"
                        | "org.eclipse.elk.portLabels.placement"
                        | "org.eclipse.elk.edgeLabels.placement"
                        | "org.eclipse.elk.edgeRouting"
                        | "org.eclipse.elk.spacing.nodeNode"
                        | "org.eclipse.elk.layered.spacing.nodeNodeBetweenLayers"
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
    let mut node_mut = node.borrow_mut();
    // Prioritize the longer estimated dependency paths. Ties use input order.
    let priority = parent_cost + node_mut.children().len() + node_mut.contained_edges().len();
    let index = planes.len();
    planes.push(Plane {
        node: node.clone(),
        parent,
        priority,
        children: vec![],
        remaining: 0,
        imported: None,
    });
    let children: Vec<_> = node_mut
        .children()
        .iter()
        .filter(|child| child.borrow().is_hierarchical())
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

struct Work {
    index: usize,
    graph: LGraphRef,
}

fn worker(jobs: &Mutex<mpsc::Receiver<Work>>, done: mpsc::Sender<(usize, thread::Result<()>)>) {
    let mut engine = ElkLayered::new();
    loop {
        let job = jobs.lock().unwrap().recv();
        let Ok(job) = job else { return };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            engine.do_layout(&job.graph, None)
        }));
        let failed = result.is_err();
        if done.send((job.index, result)).is_err() || failed {
            return;
        }
    }
}

pub(super) fn try_layout(root: &ElkNodeRef) -> bool {
    let cap = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_THREADS)
        - 1;
    if ACTIVE_HELPERS.load(Ordering::Relaxed) >= cap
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
    let Some(pool) = root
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
    let mut independent = Independent { valid: true, pool };
    ElkUtil::apply_visitors(root, &mut [&mut independent]);
    if !independent.valid {
        return false;
    }

    let Some(mut slots) = HelperSlots::acquire(&ACTIVE_HELPERS, cap, ready.len()) else {
        return false;
    };
    let (schedule, jobs) = mpsc::channel();
    let jobs = Mutex::new(jobs);
    thread::scope(|scope| {
        // The sender must drop before the scope joins its receivers on unwind.
        let schedule = schedule;
        let (done, completed) = mpsc::channel();
        let mut spawned = 0;
        for _ in 0..slots.count {
            let done = done.clone();
            let jobs = &jobs;
            if thread::Builder::new()
                .spawn_scoped(scope, move || worker(jobs, done))
                .is_err()
            {
                break;
            }
            spawned += 1;
        }
        drop(done);
        slots.release_unstarted(spawned);
        if spawned == 0 {
            return false;
        }
        let mut running_on_helpers = 0;
        let mut caller = ElkLayered::new();
        loop {
            // Keep one pre-imported job available while the caller is busy
            // committing completed children or importing their newly ready parent.
            while running_on_helpers < spawned || (running_on_helpers == spawned && ready.len() > 1)
            {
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
                schedule
                    .send(Work { index, graph })
                    .expect("hierarchy workers stopped");
                running_on_helpers += 1;
            }
            // Give newly unblocked parent graphs first choice of a helper. When
            // no completion is waiting and the helpers have a full queue, the
            // caller can execute another independent graph within the same cap.
            let finished = if ready.is_empty() {
                Some(completed.recv().expect("hierarchy workers stopped"))
            } else {
                completed.try_recv().ok()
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
