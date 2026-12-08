use std::collections::HashSet;
use std::hash::Hash;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::{MapPropertyHolder, Property};
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkGraphElementRef, ElkNodeRef};

use crate::org::eclipse::elk::core::data::LayoutMetaDataService;
use crate::org::eclipse::elk::core::options::CoreOptions;
use crate::org::eclipse::elk::core::util::adapters::{GraphElementAdapter, NodeAdapter};
use crate::org::eclipse::elk::core::util::java_parse::java_split_literal;
use crate::org::eclipse::elk::core::validation::GraphIssue;

pub mod abstract_random_list_accessor;
pub mod adapters;
pub mod algorithm_factory;
pub mod box_layout_provider;
pub mod default_factory;
pub mod elk_spacings;
pub mod elk_trace;
pub mod elk_util;
pub mod exclusive_bounds;
pub mod fixed_layout_provider;
pub mod instance_pool;
pub mod internal;
pub mod java_hash_set;
pub mod java_math;
pub mod java_parse;
pub mod java_tim_sort;
pub mod java_trig;
pub mod maybe;
pub mod pair;
pub mod persistence;
pub mod progress_monitor;
pub mod property_constants_delegator;
pub mod quadruple;
pub mod random_layout_provider;
pub mod selection;
pub mod triple;
pub mod wrapped_exception;

pub use abstract_random_list_accessor::AbstractRandomListAccessor;
pub use algorithm_factory::AlgorithmFactory;
pub use box_layout_provider::BoxLayoutProvider;
pub use default_factory::DefaultFactory;
pub use elk_spacings::ElkSpacings;
pub use elk_util::ElkUtil;
pub use exclusive_bounds::ExclusiveBounds;
pub use fixed_layout_provider::FixedLayoutProvider;
pub use instance_pool::{IFactory, InstancePool};
pub use maybe::Maybe;
pub use pair::{FirstComparator, Pair, SecondComparator};
pub use persistence::{
    ElkGraphResource, ElkGraphResourceFactory, ElkGraphXMIHelper, ElkGraphXMISave,
};
pub use progress_monitor::{
    BasicProgressMonitor, IElkCancelIndicator, IElkProgressMonitor, LoggedGraph, LoggedGraphType,
    NullElkProgressMonitor,
};
pub use property_constants_delegator::PropertyConstantsDelegator;
pub use quadruple::Quadruple;
pub use random_layout_provider::RandomLayoutProvider;
pub use selection::{DefaultSelectionIterator, SelectionIterator};
pub use triple::Triple;
pub use wrapped_exception::WrappedException;

pub trait IDataObject: Clone + Send + Sync + 'static {}

pub trait IGraphElementVisitor {
    fn visit(&mut self, element: &ElkGraphElementRef);
    fn issues(&self) -> Option<&[GraphIssue]> {
        None
    }
}

impl<F> IGraphElementVisitor for F
where
    F: FnMut(&ElkGraphElementRef),
{
    fn visit(&mut self, element: &ElkGraphElementRef) {
        self(element);
    }
}

/// Global counter for `ELK_RANDOM_TRACE` output. Increments on every
/// internal `next(bits)` call so the sequence is comparable across clones.
static RANDOM_TRACE_COUNTER: AtomicUsize = AtomicUsize::new(0);

static RANDOM_TRACE: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("ELK_RANDOM_TRACE").is_some());

#[inline]
pub(crate) fn random_trace_enabled() -> bool {
    *RANDOM_TRACE
}

#[derive(Clone, Debug)]
pub struct Random {
    state: Arc<Mutex<u64>>,
    mock_next_boolean: Arc<Mutex<Option<bool>>>,
    mock_double_sequence: Arc<Mutex<Option<MockDoubleSequence>>>,
}

#[derive(Clone, Debug)]
struct MockDoubleSequence {
    current: f64,
    step: f64,
}

impl Random {
    const MULTIPLIER: u64 = 0x5DEECE66D;
    const ADDEND: u64 = 0xB;
    const MASK: u64 = (1u64 << 48) - 1;

    pub fn new(seed: u64) -> Self {
        let scrambled = (seed ^ Self::MULTIPLIER) & Self::MASK;
        Random {
            state: Arc::new(Mutex::new(scrambled)),
            mock_next_boolean: Arc::new(Mutex::new(None)),
            mock_double_sequence: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_seed(&mut self, seed: u64) {
        let scrambled = (seed ^ Self::MULTIPLIER) & Self::MASK;
        {
            let mut state = self.state.lock();
            *state = scrambled;
            if random_trace_enabled() {
                eprintln!("RANDOM_TRACE set_seed({seed}) -> state=0x{scrambled:012x}");
            }
        }
    }

    pub fn next_double(&mut self) -> f64 {
        {
            let mut sequence = self.mock_double_sequence.lock();
            if let Some(sequence) = sequence.as_mut() {
                sequence.current += sequence.step;
                let value = sequence.current;
                if random_trace_enabled() {
                    eprintln!("RANDOM_TRACE next_double -> {value:.7}");
                }
                return value;
            }
        }
        let high = self.next(26) as u64;
        let low = self.next(27) as u64;
        let value = ((high << 27) + low) as f64 / ((1u64 << 53) as f64);
        if random_trace_enabled() {
            eprintln!("RANDOM_TRACE next_double -> {value:.7}");
        }
        value
    }

    pub fn next_float(&mut self) -> f64 {
        let use_mock = self.mock_double_sequence.lock().is_some();
        if use_mock {
            let value = self.next_double();
            // next_double already printed the trace; re-print at next_float level
            if random_trace_enabled() {
                eprintln!("RANDOM_TRACE next_float -> {:.7}", value as f32);
            }
            return value as f32 as f64;
        }
        let raw = self.next(24);
        // Match Java's nextFloat() precision: return 32-bit float converted to f64
        // Java: return next(24) / ((float)(1 << 24));
        let value = ((raw as f32) / ((1u32 << 24) as f32)) as f64;
        if random_trace_enabled() {
            eprintln!("RANDOM_TRACE next_float -> {value:.7}");
        }
        value
    }

    pub fn next_long(&mut self) -> i64 {
        // Match java.util.Random#nextLong():
        // return ((long)(next(32)) << 32) + next(32);
        let high = self.next(32) as i32 as i64;
        let low = self.next(32) as i32 as i64;
        let value = (high << 32).wrapping_add(low);
        if random_trace_enabled() {
            eprintln!("RANDOM_TRACE next_long -> {value}");
        }
        value
    }

    pub fn next_boolean(&mut self) -> bool {
        {
            let next_boolean = self.mock_next_boolean.lock();
            if let Some(value) = *next_boolean {
                if random_trace_enabled() {
                    eprintln!("RANDOM_TRACE next_boolean -> {value}");
                }
                return value;
            }
        }
        let value = self.next(1) != 0;
        if random_trace_enabled() {
            eprintln!("RANDOM_TRACE next_boolean -> {value}");
        }
        value
    }

    pub fn next_int(&mut self, bound: i32) -> i32 {
        if bound <= 0 {
            panic!("bound must be positive");
        }
        let value = if (bound & -bound) == bound {
            (((bound as i64) * (self.next(31) as i64)) >> 31) as i32
        } else {
            loop {
                let bits = self.next(31) as i32;
                let val = bits % bound;
                if bits - val + (bound - 1) >= 0 {
                    break val;
                }
            }
        };
        if random_trace_enabled() {
            eprintln!("RANDOM_TRACE next_int({bound}) -> {value}");
        }
        value
    }

    fn next(&mut self, bits: u32) -> u32 {
        let mut state = self.state.lock();        *state = (state
            .wrapping_mul(Self::MULTIPLIER)
            .wrapping_add(Self::ADDEND))
            & Self::MASK;
        let value = (*state >> (48 - bits)) as u32;
        if random_trace_enabled() {
            let n = RANDOM_TRACE_COUNTER.fetch_add(1, Ordering::SeqCst);
            eprintln!("RANDOM_TRACE [{n}] next({bits}) -> {value}  seed=0x{:012x}", *state);
        }
        value
    }

    pub fn set_mock_next_boolean(&mut self, value: bool) {
        {
            let mut next_boolean = self.mock_next_boolean.lock();
            *next_boolean = Some(value);
        }
    }

    pub fn clear_mock_next_boolean(&mut self) {
        {
            let mut next_boolean = self.mock_next_boolean.lock();
            *next_boolean = None;
        }
    }

    pub fn set_mock_double_sequence(&mut self, start: f64, step: f64) {
        {
            let mut sequence = self.mock_double_sequence.lock();
            *sequence = Some(MockDoubleSequence {
                current: start,
                step,
            });
        }
    }

    pub fn clear_mock_double_sequence(&mut self) {
        {
            let mut sequence = self.mock_double_sequence.lock();
            *sequence = None;
        }
    }
}

impl Default for Random {
    fn default() -> Self {
        Random::new(0)
    }
}

#[derive(Clone, Debug)]
pub struct LinkedHashSet<T: Eq + Hash + Clone> {
    order: Vec<T>,
    set: HashSet<T>,
}

impl<T: Eq + Hash + Clone> LinkedHashSet<T> {
    pub fn new() -> Self {
        LinkedHashSet {
            order: Vec::new(),
            set: HashSet::new(),
        }
    }

    pub fn insert(&mut self, value: T) {
        if self.set.insert(value.clone()) {
            self.order.push(value);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.order.iter()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

impl<T: Eq + Hash + Clone> PartialEq for LinkedHashSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.set == other.set
    }
}

impl<T: Eq + Hash + Clone> Eq for LinkedHashSet<T> {}

impl<T: Eq + Hash + Clone> Default for LinkedHashSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Eq + Hash + Clone> std::iter::FromIterator<T> for LinkedHashSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut set = LinkedHashSet::new();
        for item in iter {
            set.insert(item);
        }
        set
    }
}

pub trait EnumSetType: Copy + Ord + 'static {
    fn variants() -> &'static [Self];

    #[inline]
    fn variant_index(self) -> usize {
        for (idx, variant) in Self::variants().iter().enumerate() {
            if *variant == self {
                return idx;
            }
        }
        panic!("EnumSetType variant missing from variants()")
    }
}

/// Compact `u64` bitmask set for `EnumSetType` enums (`<= 64` variants, `Copy`, zero heap allocation).
///
/// Iteration yields variants in `T::variants()` order (matching `Ord` order for all ELK enums).
pub struct EnumSet<T: EnumSetType> {
    bits: u64,
    _marker: std::marker::PhantomData<T>,
}

impl<T: EnumSetType> Copy for EnumSet<T> {}

impl<T: EnumSetType> Clone for EnumSet<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: EnumSetType> PartialEq for EnumSet<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.bits == other.bits
    }
}

impl<T: EnumSetType> Eq for EnumSet<T> {}

impl<T: EnumSetType> Hash for EnumSet<T> {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.bits.hash(state);
    }
}

impl<T: EnumSetType + std::fmt::Debug> std::fmt::Debug for EnumSet<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

pub struct EnumSetIter<T: EnumSetType> {
    bits: u64,
    _marker: std::marker::PhantomData<T>,
}

impl<T: EnumSetType> Iterator for EnumSetIter<T> {
    type Item = &'static T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.bits == 0 {
            return None;
        }
        let idx = self.bits.trailing_zeros() as usize;
        self.bits &= self.bits - 1;
        Some(&T::variants()[idx])
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.bits.count_ones() as usize;
        (len, Some(len))
    }
}

impl<T: EnumSetType> ExactSizeIterator for EnumSetIter<T> {
    #[inline]
    fn len(&self) -> usize {
        self.bits.count_ones() as usize
    }
}

impl<T: EnumSetType> EnumSet<T> {
    #[inline]
    fn bit_mask(value: T) -> u64 {
        let idx = value.variant_index();
        assert!(
            idx < 64 && idx < T::variants().len(),
            "EnumSet variant index out of bounds"
        );
        1u64 << idx
    }

    #[inline]
    pub const fn none_of() -> Self {
        EnumSet {
            bits: 0,
            _marker: std::marker::PhantomData,
        }
    }

    #[inline]
    pub fn all_of() -> Self {
        let count = T::variants().len();
        assert!(count <= 64, "EnumSet supports at most 64 variants");
        let bits = if count == 64 {
            u64::MAX
        } else {
            (1u64 << count) - 1
        };
        EnumSet {
            bits,
            _marker: std::marker::PhantomData,
        }
    }

    #[inline]
    pub fn of(values: &[T]) -> Self {
        let mut bits = 0u64;
        for value in values {
            bits |= Self::bit_mask(*value);
        }
        EnumSet {
            bits,
            _marker: std::marker::PhantomData,
        }
    }

    #[inline]
    pub fn insert(&mut self, value: T) {
        self.bits |= Self::bit_mask(value);
    }

    #[inline]
    pub fn remove(&mut self, value: &T) {
        self.bits &= !Self::bit_mask(*value);
    }

    #[inline]
    pub fn contains(&self, value: &T) -> bool {
        (self.bits & Self::bit_mask(*value)) != 0
    }

    #[inline]
    pub fn iter(&self) -> EnumSetIter<T> {
        EnumSetIter {
            bits: self.bits,
            _marker: std::marker::PhantomData,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.bits.count_ones() as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.bits == 0
    }
}

impl<T: EnumSetType> Default for EnumSet<T> {
    #[inline]
    fn default() -> Self {
        Self::none_of()
    }
}

#[derive(Clone, Default)]
pub struct IndividualSpacings {
    holder: MapPropertyHolder,
}

impl IndividualSpacings {
    const SERIALIZED_OPTION_SEPARATOR: &'static str = ";,;";

    pub fn new() -> Self {
        IndividualSpacings {
            holder: MapPropertyHolder::new(),
        }
    }

    pub fn from_other(other: &IndividualSpacings) -> Self {
        IndividualSpacings {
            holder: other.holder.clone(),
        }
    }

    pub fn properties(&self) -> &MapPropertyHolder {
        &self.holder
    }

    pub fn properties_mut(&mut self) -> &mut MapPropertyHolder {
        &mut self.holder
    }

    pub fn get_individual_or_inherited<T: Clone + Send + Sync + 'static>(
        node: &ElkNodeRef,
        property: &Property<T>,
    ) -> Option<T> {
        let mut result = with_node_properties_mut(node, |props| {
            let mut individual = props.get_property(CoreOptions::SPACING_INDIVIDUAL)?;
            if individual.properties().has_property(property) {
                individual.properties_mut().get_property(property)
            } else {
                None
            }
        });

        if result.is_none() {
            let parent = node.borrow().parent();
            if let Some(parent) = parent {
                result = with_node_properties_mut(&parent, |props| props.get_property(property));
            }
        }

        result
    }

    pub fn get_individual_or_inherited_adapter<T, N, U>(
        node: &N,
        property: &Property<T>,
    ) -> Option<T>
    where
        T: Clone + Send + Sync + 'static,
        U: 'static,
        N: NodeAdapter<U>,
        N::Graph: GraphElementAdapter<U>,
    {
        let mut result = None;

        if node.has_property(CoreOptions::SPACING_INDIVIDUAL) {
            if let Some(mut individual) = node.get_property(CoreOptions::SPACING_INDIVIDUAL) {
                if individual.properties().has_property(property) {
                    result = individual.properties_mut().get_property(property);
                }
            }
        }

        if result.is_none() {
            if let Some(graph) = node.get_graph() {
                result = graph.get_property(property);
            }
        }

        if result.is_none() {
            result = property.get_default();
        }

        result
    }

    /// Java `IndividualSpacings.parse`: options separated by `;,;`, each an id and a value
    /// separated by `:`. Java splits both with `String.split`, so a third part after another
    /// `:` is ignored and a missing value makes the string invalid.
    pub fn parse(&mut self, value: &str) -> Result<(), String> {
        if value.is_empty() {
            return Ok(());
        }

        for option_string in java_split_literal(value, Self::SERIALIZED_OPTION_SEPARATOR) {
            let option = java_split_literal(option_string, ":");
            let option_id = option
                .first()
                .ok_or_else(|| "Invalid option entry.".to_string())?;
            let option_data = LayoutMetaDataService::get_instance()
                .get_option_data_by_suffix(option_id)
                .ok_or_else(|| format!("Invalid option id: {option_id}"))?;
            let option_value = option
                .get(1)
                .ok_or_else(|| "Invalid option entry.".to_string())?;
            let parsed_value = option_data
                .parse_value(option_value)
                .ok_or_else(|| format!("Invalid option value: {option_value}"))?;
            self.holder
                .set_property_any(option_data.id(), Some(parsed_value));
        }

        Ok(())
    }
}

impl IDataObject for IndividualSpacings {}

impl std::fmt::Display for IndividualSpacings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let serialized = self
            .holder
            .iter()
            .filter_map(|(id, value)| {
                property_value_to_string(id.as_str(), value).map(|serialized| format!("{id}:{serialized}"))
            })
            .collect::<Vec<_>>()
            .join(Self::SERIALIZED_OPTION_SEPARATOR);
        write!(f, "{serialized}")
    }
}

fn property_value_to_string(
    property_id: &str,
    value: &org_eclipse_elk_graph::org::eclipse::elk::graph::properties::PropertyValue,
) -> Option<String> {
    use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::PropertyValue;

    if let Some(any) = value.as_resolved_any() {
        any_value_to_string(any)
    } else if let PropertyValue::Proxy(proxy) = value {
        proxy
            .resolve_value(property_id)
            .and_then(|resolved| any_value_to_string(resolved.as_ref()))
    } else {
        None
    }
}

fn any_value_to_string(value: &dyn std::any::Any) -> Option<String> {
    if let Some(value) = value.downcast_ref::<f64>() {
        return Some(value.to_string());
    }
    if let Some(value) = value.downcast_ref::<i32>() {
        return Some(value.to_string());
    }
    if let Some(value) = value.downcast_ref::<bool>() {
        return Some(value.to_string());
    }
    if let Some(value) = value.downcast_ref::<String>() {
        return Some(value.clone());
    }
    if let Some(value) = value.downcast_ref::<crate::org::eclipse::elk::core::math::KVector>() {
        return Some(format!("({},{})", value.x, value.y));
    }
    if let Some(value) = value.downcast_ref::<crate::org::eclipse::elk::core::math::KVectorChain>()
    {
        return Some(value.to_string());
    }
    if let Some(value) = value.downcast_ref::<crate::org::eclipse::elk::core::math::ElkPadding>() {
        return Some(spacing_to_string(
            value.top,
            value.left,
            value.bottom,
            value.right,
        ));
    }
    if let Some(value) = value.downcast_ref::<crate::org::eclipse::elk::core::math::ElkMargin>() {
        return Some(spacing_to_string(
            value.top,
            value.left,
            value.bottom,
            value.right,
        ));
    }
    None
}

fn spacing_to_string(top: f64, left: f64, bottom: f64, right: f64) -> String {
    format!("[top={top},left={left},bottom={bottom},right={right}]")
}

fn with_node_properties_mut<R>(
    node: &ElkNodeRef,
    f: impl FnOnce(&mut MapPropertyHolder) -> R,
) -> R {
    let mut node_mut = node.borrow_mut();
    let props = node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut();
    f(props)
}

#[cfg(test)]
mod enum_set_tests {
    use super::*;
    use crate::org::eclipse::elk::core::options::{
        ContentAlignment, NodeLabelPlacement, PortLabelPlacement, PortSide, SizeConstraint,
        SizeOptions,
    };

    fn assert_enum_set_invariants<T: EnumSetType + std::fmt::Debug>() {
        assert_eq!(std::mem::size_of::<EnumSet<T>>(), std::mem::size_of::<u64>());
        let variants = T::variants();
        assert!(variants.len() <= 64);
        for (i, v) in variants.iter().enumerate() {
            assert_eq!(v.variant_index(), i);
            if i > 0 {
                assert!(variants[i - 1] < *v);
            }
        }
        let all = EnumSet::<T>::all_of();
        assert_eq!(all.len(), variants.len());
        let collected: Vec<T> = all.iter().copied().collect();
        assert_eq!(collected.as_slice(), variants);

        let mut set = EnumSet::<T>::none_of();
        assert!(set.is_empty());
        for v in variants.iter().rev() {
            set.insert(*v);
        }
        assert_eq!(set, all);
        set.remove(&variants[0]);
        assert!(!set.contains(&variants[0]));
        assert_eq!(set.len(), variants.len() - 1);
    }

    #[test]
    fn bitset_enum_set_preserves_ord_iteration_and_copy_semantics() {
        assert_enum_set_invariants::<PortSide>();
        assert_enum_set_invariants::<ContentAlignment>();
        assert_enum_set_invariants::<SizeOptions>();
        assert_enum_set_invariants::<SizeConstraint>();
        assert_enum_set_invariants::<NodeLabelPlacement>();
        assert_enum_set_invariants::<PortLabelPlacement>();
    }
}
