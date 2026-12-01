use std::sync::OnceLock;

use crate::org::eclipse::elk::alg::layered::layered_layout_provider::LayeredLayoutProvider;
use crate::org::eclipse::elk::alg::layered::options::LayeredMetaDataProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{AlgorithmFactory, InstancePool};
use std::sync::Arc;

/// Mirrors Java `PlainJavaInitialization.initializePlainJavaLayout()` for layered tests.
pub fn initialize_plain_java_layout() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let service = LayoutMetaDataService::get_instance();
        service.register_layout_meta_data_provider(&LayeredMetaDataProvider);
        install_layered_provider(service);
    });
}

/// Register the layered engine together with its native hierarchy implementation.
pub fn install_layered_provider(service: &LayoutMetaDataService) {
    let factory = AlgorithmFactory::new(|| Box::new(LayeredLayoutProvider::new()));
    let pool = Arc::new(InstancePool::new(Box::new(factory)));
    #[cfg(not(target_arch = "wasm32"))]
    service.override_algorithm_provider_pool_with_private_layout(
        "org.eclipse.elk.layered", pool, super::independent_hierarchy::try_layout,
    );
    #[cfg(target_arch = "wasm32")]
    service.override_algorithm_provider_pool("org.eclipse.elk.layered", pool);
}
