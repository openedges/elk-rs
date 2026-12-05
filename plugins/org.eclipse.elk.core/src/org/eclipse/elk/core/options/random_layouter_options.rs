use std::sync::LazyLock;

use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;

use crate::org::eclipse::elk::core::math::ElkPadding;
use crate::org::eclipse::elk::core::options::CoreOptions;

pub struct RandomLayouterOptions;

static PADDING_PROPERTY: LazyLock<Property<ElkPadding>> =
    LazyLock::new(|| Property::from_property(CoreOptions::PADDING, ElkPadding::with_any(15.0)));
static SPACING_NODE_NODE_PROPERTY: LazyLock<Property<f64>> =
    LazyLock::new(|| Property::from_property(CoreOptions::SPACING_NODE_NODE, 15.0));
static RANDOM_SEED_PROPERTY: LazyLock<Property<i32>> =
    LazyLock::new(|| Property::from_property(CoreOptions::RANDOM_SEED, 0));
static ASPECT_RATIO_PROPERTY: LazyLock<Property<f64>> =
    LazyLock::new(|| Property::from_property(CoreOptions::ASPECT_RATIO, f64::from(1.6_f32)));

impl RandomLayouterOptions {
    pub const ALGORITHM_ID: &'static str = "org.eclipse.elk.random";

    pub const PADDING: &'static LazyLock<Property<ElkPadding>> = &PADDING_PROPERTY;
    pub const SPACING_NODE_NODE: &'static LazyLock<Property<f64>> = &SPACING_NODE_NODE_PROPERTY;
    pub const RANDOM_SEED: &'static LazyLock<Property<i32>> = &RANDOM_SEED_PROPERTY;
    pub const ASPECT_RATIO: &'static LazyLock<Property<f64>> = &ASPECT_RATIO_PROPERTY;
}
