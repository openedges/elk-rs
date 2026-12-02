use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::GraphFeature;

use crate::org::eclipse::elk::core::abstract_layout_provider::AbstractLayoutProvider;
use crate::org::eclipse::elk::core::data::ILayoutMetaData;
use crate::org::eclipse::elk::core::util::InstancePool;
use crate::org::eclipse::elk::core::validation::IValidatingGraphElementVisitor;

pub type ValidatorFactory = Arc<dyn Fn() -> Box<dyn IValidatingGraphElementVisitor> + Send + Sync>;

// Resolution clones algorithm metadata for each layout node. Keep the registered
// option/default table shared until a caller actually edits a metadata snapshot.
type KnownOptions = HashMap<String, Option<Arc<dyn Any + Send + Sync>>>;

#[derive(Clone)]
struct LayoutAlgorithmDataInner {
    id: String,
    name: String,
    description: String,
    category_id: Option<String>,
    bundle_name: Option<String>,
    defining_bundle_id: Option<String>,
    preview_image_path: Option<String>,
    validator_factory: Option<ValidatorFactory>,
    provider_pool: Option<Arc<InstancePool<Box<dyn AbstractLayoutProvider>>>>,
    supported_features: HashSet<GraphFeature>,
    known_options: Arc<KnownOptions>,
}

/// Metadata descriptor for a layout algorithm.
///
/// Backed by a copy-on-write `Arc` so cloning during algorithm resolution and
/// `MapPropertyHolder` inline storage (`8` bytes) incurs zero heap allocations.
#[derive(Clone)]
pub struct LayoutAlgorithmData {
    inner: Arc<LayoutAlgorithmDataInner>,
}

impl LayoutAlgorithmData {
    pub fn new(id: impl Into<String>) -> Self {
        LayoutAlgorithmData {
            inner: Arc::new(LayoutAlgorithmDataInner {
                id: id.into(),
                name: String::new(),
                description: String::new(),
                category_id: None,
                bundle_name: None,
                defining_bundle_id: None,
                preview_image_path: None,
                validator_factory: None,
                provider_pool: None,
                supported_features: HashSet::new(),
                known_options: Arc::default(),
            }),
        }
    }

    pub fn with_validator(id: impl Into<String>, factory: ValidatorFactory) -> Self {
        LayoutAlgorithmData {
            inner: Arc::new(LayoutAlgorithmDataInner {
                id: id.into(),
                name: String::new(),
                description: String::new(),
                category_id: None,
                bundle_name: None,
                defining_bundle_id: None,
                preview_image_path: None,
                validator_factory: Some(factory),
                provider_pool: None,
                supported_features: HashSet::new(),
                known_options: Arc::default(),
            }),
        }
    }

    #[inline]
    pub fn id(&self) -> &str {
        &self.inner.id
    }

    #[inline]
    pub fn name(&self) -> &str {
        &self.inner.name
    }

    #[inline]
    pub fn description(&self) -> &str {
        &self.inner.description
    }

    #[inline]
    pub fn category_id(&self) -> Option<&str> {
        self.inner.category_id.as_deref()
    }

    #[inline]
    pub fn bundle_name(&self) -> Option<&str> {
        self.inner.bundle_name.as_deref()
    }

    #[inline]
    pub fn defining_bundle_id(&self) -> Option<&str> {
        self.inner.defining_bundle_id.as_deref()
    }

    #[inline]
    pub fn preview_image_path(&self) -> Option<&str> {
        self.inner.preview_image_path.as_deref()
    }

    pub fn set_name(&mut self, name: impl Into<String>) -> &mut Self {
        Arc::make_mut(&mut self.inner).name = name.into();
        self
    }

    pub fn set_description(&mut self, description: impl Into<String>) -> &mut Self {
        Arc::make_mut(&mut self.inner).description = description.into();
        self
    }

    pub fn set_category_id(&mut self, category_id: Option<impl Into<String>>) -> &mut Self {
        Arc::make_mut(&mut self.inner).category_id = category_id.map(Into::into);
        self
    }

    pub fn set_bundle_name(&mut self, bundle_name: Option<impl Into<String>>) -> &mut Self {
        Arc::make_mut(&mut self.inner).bundle_name = bundle_name.map(Into::into);
        self
    }

    pub fn set_defining_bundle_id(
        &mut self,
        defining_bundle_id: Option<impl Into<String>>,
    ) -> &mut Self {
        Arc::make_mut(&mut self.inner).defining_bundle_id = defining_bundle_id.map(Into::into);
        self
    }

    pub fn set_preview_image_path(
        &mut self,
        preview_image_path: Option<impl Into<String>>,
    ) -> &mut Self {
        Arc::make_mut(&mut self.inner).preview_image_path = preview_image_path.map(Into::into);
        self
    }

    #[inline]
    pub fn validator_factory(&self) -> Option<&ValidatorFactory> {
        self.inner.validator_factory.as_ref()
    }

    pub fn set_validator_factory(&mut self, factory: Option<ValidatorFactory>) -> &mut Self {
        Arc::make_mut(&mut self.inner).validator_factory = factory;
        self
    }

    #[inline]
    pub fn provider_pool(&self) -> Option<Arc<InstancePool<Box<dyn AbstractLayoutProvider>>>> {
        self.inner.provider_pool.clone()
    }

    pub fn set_provider_pool(
        &mut self,
        pool: Option<Arc<InstancePool<Box<dyn AbstractLayoutProvider>>>>,
    ) -> &mut Self {
        Arc::make_mut(&mut self.inner).provider_pool = pool;
        self
    }

    pub fn with_provider_pool(
        mut self,
        pool: Arc<InstancePool<Box<dyn AbstractLayoutProvider>>>,
    ) -> Self {
        Arc::make_mut(&mut self.inner).provider_pool = Some(pool);
        self
    }

    pub fn add_known_option_id(&mut self, option_id: impl Into<String>) {
        let inner = Arc::make_mut(&mut self.inner);
        Arc::make_mut(&mut inner.known_options).insert(option_id.into(), None);
    }

    pub fn add_known_option_default(
        &mut self,
        option_id: impl Into<String>,
        default_value: Option<Arc<dyn Any + Send + Sync>>,
    ) {
        let inner = Arc::make_mut(&mut self.inner);
        Arc::make_mut(&mut inner.known_options).insert(option_id.into(), default_value);
    }

    #[inline]
    pub fn knows_option(&self, option_id: &str) -> bool {
        self.inner.known_options.contains_key(option_id)
    }

    #[inline]
    pub fn known_option_ids(&self) -> impl Iterator<Item = &String> {
        self.inner.known_options.keys()
    }

    #[inline]
    pub fn default_value_any(&self, option_id: &str) -> Option<Arc<dyn Any + Send + Sync>> {
        self.inner
            .known_options
            .get(option_id)
            .and_then(|value| value.as_ref().map(Arc::clone))
    }

    #[inline]
    pub fn supports_feature(&self, feature: GraphFeature) -> bool {
        self.inner.supported_features.contains(&feature)
    }

    #[inline]
    pub fn supported_features(&self) -> &HashSet<GraphFeature> {
        &self.inner.supported_features
    }

    pub fn add_supported_feature(&mut self, feature: GraphFeature) -> &mut Self {
        Arc::make_mut(&mut self.inner)
            .supported_features
            .insert(feature);
        self
    }

    pub fn set_supported_features(&mut self, features: HashSet<GraphFeature>) -> &mut Self {
        Arc::make_mut(&mut self.inner).supported_features = features;
        self
    }
}

impl ILayoutMetaData for LayoutAlgorithmData {
    fn id(&self) -> &str {
        self.id()
    }

    fn name(&self) -> &str {
        self.name()
    }

    fn description(&self) -> &str {
        self.description()
    }
}

impl std::fmt::Debug for LayoutAlgorithmData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayoutAlgorithmData")
            .field("id", &self.inner.id)
            .finish()
    }
}

impl PartialEq for LayoutAlgorithmData {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) || self.inner.id == other.inner.id
    }
}

impl Eq for LayoutAlgorithmData {}

impl Hash for LayoutAlgorithmData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.inner.id.hash(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_a_clone_preserves_registered_option_defaults() {
        let mut registered = LayoutAlgorithmData::new("algorithm");
        registered.add_known_option_default("spacing", Some(Arc::new(12_i32)));
        let mut copy = registered.clone();
        copy.add_known_option_default("spacing", Some(Arc::new(24_i32)));
        copy.add_known_option_id("new");

        assert!(!registered.knows_option("new"));
        assert_eq!(*registered.default_value_any("spacing").unwrap().downcast::<i32>().unwrap(), 12);
        assert_eq!(*copy.default_value_any("spacing").unwrap().downcast::<i32>().unwrap(), 24);
    }
}
