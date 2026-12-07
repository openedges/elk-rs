use std::sync::LazyLock;

use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;

use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;

use super::{
    CompactionStrategy, RootSelection, SpanningTreeCostFunction, StructureExtractionStrategy,
    TreeConstructionStrategy,
};

pub static UNDERLYING_LAYOUT_ALGORITHM_PROPERTY: LazyLock<Property<String>> =
    LazyLock::new(|| Property::new("org.eclipse.elk.underlyingLayoutAlgorithm"));

pub static STRUCTURE_EXTRACTION_STRATEGY_PROPERTY: LazyLock<Property<StructureExtractionStrategy>> =
    LazyLock::new(|| {
        Property::with_default(
            "org.eclipse.elk.structure.structureExtractionStrategy",
            StructureExtractionStrategy::DelaunayTriangulation,
        )
    });

pub static PROCESSING_ORDER_TREE_CONSTRUCTION_PROPERTY: LazyLock<
    Property<TreeConstructionStrategy>,
> = LazyLock::new(|| {
    Property::with_default(
        "org.eclipse.elk.processingOrder.treeConstruction",
        TreeConstructionStrategy::MinimumSpanningTree,
    )
});

pub static PROCESSING_ORDER_SPANNING_TREE_COST_FUNCTION_PROPERTY: LazyLock<
    Property<SpanningTreeCostFunction>,
> = LazyLock::new(|| {
    Property::with_default(
        "org.eclipse.elk.processingOrder.spanningTreeCostFunction",
        SpanningTreeCostFunction::CircleUnderlap,
    )
});

pub static PROCESSING_ORDER_PREFERRED_ROOT_PROPERTY: LazyLock<Property<String>> =
    LazyLock::new(|| Property::new("org.eclipse.elk.processingOrder.preferredRoot"));

pub static PROCESSING_ORDER_ROOT_SELECTION_PROPERTY: LazyLock<Property<RootSelection>> =
    LazyLock::new(|| {
        Property::with_default(
            "org.eclipse.elk.processingOrder.rootSelection",
            RootSelection::CenterNode,
        )
    });

pub static COMPACTION_COMPACTION_STRATEGY_PROPERTY: LazyLock<Property<CompactionStrategy>> =
    LazyLock::new(|| {
        Property::with_default(
            "org.eclipse.elk.compaction.compactionStrategy",
            CompactionStrategy::DepthFirst,
        )
    });

pub static COMPACTION_ORTHOGONAL_PROPERTY: LazyLock<Property<bool>> =
    LazyLock::new(|| Property::with_default("org.eclipse.elk.compaction.orthogonal", false));

pub static OVERLAP_REMOVAL_MAX_ITERATIONS_PROPERTY: LazyLock<Property<i32>> =
    LazyLock::new(|| Property::with_default("org.eclipse.elk.overlapRemoval.maxIterations", 64));

pub static OVERLAP_REMOVAL_RUN_SCANLINE_PROPERTY: LazyLock<Property<bool>> =
    LazyLock::new(|| Property::with_default("org.eclipse.elk.overlapRemoval.runScanline", true));

// SPOrE.melk declares the same defaults for both algorithms:
// `supports org.eclipse.elk.padding = new ElkPadding(8)`, `spacing.nodeNode = 8`,
// `debugMode = false`, `randomSeed = 1`. The generated `SporeOverlapRemovalOptions` and
// `SporeCompactionOptions` carry them as the defaults of their own properties.
pub static PADDING_PROPERTY: LazyLock<Property<ElkPadding>> =
    LazyLock::new(|| Property::from_property(CoreOptions::PADDING, ElkPadding::with_any(8.0)));

pub static SPACING_NODE_NODE_PROPERTY: LazyLock<Property<f64>> =
    LazyLock::new(|| Property::from_property(CoreOptions::SPACING_NODE_NODE, 8.0));

pub static DEBUG_MODE_PROPERTY: LazyLock<Property<bool>> =
    LazyLock::new(|| Property::from_property(CoreOptions::DEBUG_MODE, false));

pub static RANDOM_SEED_PROPERTY: LazyLock<Property<i32>> =
    LazyLock::new(|| Property::from_property(CoreOptions::RANDOM_SEED, 1));

pub struct SporeCommonOptions;

impl SporeCommonOptions {
    pub const UNDERLYING_LAYOUT_ALGORITHM: &'static LazyLock<Property<String>> =
        &UNDERLYING_LAYOUT_ALGORITHM_PROPERTY;
    pub const STRUCTURE_EXTRACTION_STRATEGY: &'static LazyLock<
        Property<StructureExtractionStrategy>,
    > = &STRUCTURE_EXTRACTION_STRATEGY_PROPERTY;
    pub const PROCESSING_ORDER_TREE_CONSTRUCTION: &'static LazyLock<
        Property<TreeConstructionStrategy>,
    > = &PROCESSING_ORDER_TREE_CONSTRUCTION_PROPERTY;
    pub const PROCESSING_ORDER_SPANNING_TREE_COST_FUNCTION: &'static LazyLock<
        Property<SpanningTreeCostFunction>,
    > = &PROCESSING_ORDER_SPANNING_TREE_COST_FUNCTION_PROPERTY;
    pub const PROCESSING_ORDER_PREFERRED_ROOT: &'static LazyLock<Property<String>> =
        &PROCESSING_ORDER_PREFERRED_ROOT_PROPERTY;
    pub const PROCESSING_ORDER_ROOT_SELECTION: &'static LazyLock<Property<RootSelection>> =
        &PROCESSING_ORDER_ROOT_SELECTION_PROPERTY;
    pub const COMPACTION_COMPACTION_STRATEGY: &'static LazyLock<Property<CompactionStrategy>> =
        &COMPACTION_COMPACTION_STRATEGY_PROPERTY;
    pub const COMPACTION_ORTHOGONAL: &'static LazyLock<Property<bool>> =
        &COMPACTION_ORTHOGONAL_PROPERTY;
    pub const OVERLAP_REMOVAL_MAX_ITERATIONS: &'static LazyLock<Property<i32>> =
        &OVERLAP_REMOVAL_MAX_ITERATIONS_PROPERTY;
    pub const OVERLAP_REMOVAL_RUN_SCANLINE: &'static LazyLock<Property<bool>> =
        &OVERLAP_REMOVAL_RUN_SCANLINE_PROPERTY;

    pub const PADDING: &'static LazyLock<Property<ElkPadding>> = &PADDING_PROPERTY;
    pub const SPACING_NODE_NODE: &'static LazyLock<Property<f64>> = &SPACING_NODE_NODE_PROPERTY;
    pub const DEBUG_MODE: &'static LazyLock<Property<bool>> = &DEBUG_MODE_PROPERTY;
    pub const RANDOM_SEED: &'static LazyLock<Property<i32>> = &RANDOM_SEED_PROPERTY;
}
