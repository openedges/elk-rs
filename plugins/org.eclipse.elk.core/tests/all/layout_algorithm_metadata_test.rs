use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::data::{
    LayoutMetaDataService, LayoutOptionType,
};
use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_core::org::eclipse::elk::core::options::{
    CoreOptions, EdgeRouting, PackingMode, PortAlignment, TopdownNodeTypes,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::GraphFeature;

fn expect_value<T: 'static + Send + Sync>(
    value: Option<Arc<dyn std::any::Any + Send + Sync>>,
) -> Arc<T> {
    value
        .and_then(|value| value.downcast::<T>().ok())
        .expect("expected value to be set")
}

#[test]
fn layered_metadata_has_features() {
    let algo = LayoutMetaDataService::get_instance()
        .get_algorithm_data("org.eclipse.elk.layered")
        .expect("layered algorithm");
    assert!(algo.supports_feature(GraphFeature::Compound));
    assert!(algo.supports_feature(GraphFeature::Clusters));
}

#[test]
fn layered_metadata_defaults_match_core() {
    let algo = LayoutMetaDataService::get_instance()
        .get_algorithm_data("org.eclipse.elk.layered")
        .expect("layered algorithm");

    let padding = expect_value::<ElkPadding>(algo.default_value_any(CoreOptions::PADDING.id()));
    assert_eq!(*padding, ElkPadding::with_any(12.0));

    let routing =
        expect_value::<EdgeRouting>(algo.default_value_any(CoreOptions::EDGE_ROUTING.id()));
    assert_eq!(*routing, EdgeRouting::Orthogonal);

    let border_offset =
        expect_value::<f64>(algo.default_value_any(CoreOptions::PORT_BORDER_OFFSET.id()));
    assert!((*border_offset - 0.0).abs() < f64::EPSILON);

    let seed = expect_value::<i32>(algo.default_value_any(CoreOptions::RANDOM_SEED.id()));
    assert_eq!(*seed, 1);

    let aspect = expect_value::<f64>(algo.default_value_any(CoreOptions::ASPECT_RATIO.id()));
    // Layered.melk declares the default as the `float` literal `1.6f`.
    assert_eq!(*aspect, f64::from(1.6_f32));

    let priority = expect_value::<i32>(algo.default_value_any(CoreOptions::PRIORITY.id()));
    assert_eq!(*priority, 0);

    let separate = expect_value::<bool>(
        algo.default_value_any(CoreOptions::SEPARATE_CONNECTED_COMPONENTS.id()),
    );
    assert!(*separate);

    let port_alignment = expect_value::<PortAlignment>(
        algo.default_value_any(CoreOptions::PORT_ALIGNMENT_DEFAULT.id()),
    );
    assert_eq!(*port_alignment, PortAlignment::Justified);

    let node_type = expect_value::<TopdownNodeTypes>(
        algo.default_value_any(CoreOptions::TOPDOWN_NODE_TYPE.id()),
    );
    assert_eq!(*node_type, TopdownNodeTypes::HierarchicalNode);

    assert!(algo.knows_option(CoreOptions::SPACING_NODE_NODE.id()));
    assert!(algo.knows_option(CoreOptions::SPACING_COMMENT_COMMENT.id()));
    assert!(algo.knows_option(CoreOptions::SPACING_COMMENT_NODE.id()));
}

#[test]
fn layered_category_id_is_fully_qualified() {
    let service = LayoutMetaDataService::get_instance();
    let layered = service
        .get_algorithm_data("org.eclipse.elk.layered")
        .expect("layered algorithm");
    assert_eq!(layered.category_id(), Some("org.eclipse.elk.layered"));

    let category = service
        .get_category_data("org.eclipse.elk.layered")
        .expect("layered category");
    assert!(category
        .layouters()
        .iter()
        .any(|algorithm| algorithm.id() == "org.eclipse.elk.layered"));
}

#[test]
fn box_packing_mode_option_is_registered_through_core_options() {
    let service = LayoutMetaDataService::get_instance();
    let option = service
        .get_option_data(CoreOptions::BOX_PACKING_MODE.id())
        .expect("box packing mode option");
    assert_eq!(option.option_type(), LayoutOptionType::Enum);

    let default = expect_value::<PackingMode>(option.default_value());
    assert_eq!(*default, PackingMode::Simple);
    assert!(option.choices().iter().any(|choice| choice == "GROUP_DEC"));

    let box_algorithm = service
        .get_algorithm_data("org.eclipse.elk.box")
        .expect("box algorithm");
    assert!(box_algorithm.knows_option(CoreOptions::BOX_PACKING_MODE.id()));
}

#[test]
fn core_layouter_option_properties_match_algorithm_defaults() {
    use org_eclipse_elk_core::org::eclipse::elk::core::options::{
        BoxLayouterOptions, FixedLayouterOptions, RandomLayouterOptions,
    };

    let service = LayoutMetaDataService::get_instance();

    assert_eq!(
        BoxLayouterOptions::PADDING.get_default(),
        Some(ElkPadding::with_any(15.0))
    );
    assert_eq!(BoxLayouterOptions::SPACING_NODE_NODE.get_default(), Some(15.0));
    assert_eq!(BoxLayouterOptions::PRIORITY.get_default(), Some(0));
    assert_eq!(
        BoxLayouterOptions::ASPECT_RATIO.get_default(),
        Some(f64::from(1.3_f32))
    );

    assert_eq!(
        FixedLayouterOptions::PADDING.get_default(),
        Some(ElkPadding::with_any(15.0))
    );

    assert_eq!(
        RandomLayouterOptions::PADDING.get_default(),
        Some(ElkPadding::with_any(15.0))
    );
    assert_eq!(
        RandomLayouterOptions::SPACING_NODE_NODE.get_default(),
        Some(15.0)
    );
    assert_eq!(RandomLayouterOptions::RANDOM_SEED.get_default(), Some(0));
    assert_eq!(
        RandomLayouterOptions::ASPECT_RATIO.get_default(),
        Some(f64::from(1.6_f32))
    );

    // CoreOptions defaults must remain unaffected by algorithm-specific properties.
    assert_eq!(
        CoreOptions::PADDING.get_default(),
        Some(ElkPadding::with_any(12.0))
    );
    assert_eq!(CoreOptions::SPACING_NODE_NODE.get_default(), Some(20.0));
    assert_eq!(CoreOptions::ASPECT_RATIO.get_default(), None);
    assert_eq!(CoreOptions::PRIORITY.get_default(), None);
    assert_eq!(CoreOptions::RANDOM_SEED.get_default(), None);

    // LayoutAlgorithmData metadata defaults match Core.melk / Java MetaDataProvider.
    let box_algo = service
        .get_algorithm_data("org.eclipse.elk.box")
        .expect("box algorithm");
    assert_eq!(
        *expect_value::<ElkPadding>(box_algo.default_value_any(CoreOptions::PADDING.id())),
        ElkPadding::with_any(15.0)
    );
    assert_eq!(
        *expect_value::<f64>(box_algo.default_value_any(CoreOptions::SPACING_NODE_NODE.id())),
        15.0
    );
    assert_eq!(
        *expect_value::<i32>(box_algo.default_value_any(CoreOptions::PRIORITY.id())),
        0
    );
    assert_eq!(
        *expect_value::<f64>(box_algo.default_value_any(CoreOptions::ASPECT_RATIO.id())),
        f64::from(1.3_f32)
    );

    let fixed_algo = service
        .get_algorithm_data("org.eclipse.elk.fixed")
        .expect("fixed algorithm");
    assert_eq!(
        *expect_value::<ElkPadding>(fixed_algo.default_value_any(CoreOptions::PADDING.id())),
        ElkPadding::with_any(15.0)
    );

    let random_algo = service
        .get_algorithm_data("org.eclipse.elk.random")
        .expect("random algorithm");
    assert_eq!(
        *expect_value::<ElkPadding>(random_algo.default_value_any(CoreOptions::PADDING.id())),
        ElkPadding::with_any(15.0)
    );
    assert_eq!(
        *expect_value::<f64>(random_algo.default_value_any(CoreOptions::SPACING_NODE_NODE.id())),
        15.0
    );
    assert_eq!(
        *expect_value::<i32>(random_algo.default_value_any(CoreOptions::RANDOM_SEED.id())),
        0
    );
    assert_eq!(
        *expect_value::<f64>(random_algo.default_value_any(CoreOptions::ASPECT_RATIO.id())),
        f64::from(1.6_f32)
    );
}
