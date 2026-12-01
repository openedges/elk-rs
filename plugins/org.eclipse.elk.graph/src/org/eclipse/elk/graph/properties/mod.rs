use std::any::{Any, TypeId};
use std::cell::UnsafeCell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::mem::MaybeUninit;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use rustc_hash::FxHashMap;

use crate::org::eclipse::elk::graph::util::ElkReflect;

/// High bit of `len_and_tag` marks heap-owned `Box<str>` bytes.
/// Guaranteed unused for valid slice lengths since Rust restricts slice length to `<= isize::MAX`.
const PROPERTY_ID_OWNED_TAG: usize = 1usize << (usize::BITS - 1);

/// Compact, type-safe wrapper for property identifier keys (16B on 64-bit, 8B on 32-bit).
///
/// Static `&'static str` keys are copied with zero heap allocations and compared in O(1)
/// via length + pointer equality before falling back to byte comparison.
pub struct PropertyId {
    ptr: NonNull<u8>,
    len_and_tag: usize,
}

// SAFETY: `PropertyId` exclusively owns immutable UTF-8 bytes (when owned) or borrows
// `'static` UTF-8 bytes (when borrowed). No interior mutability exists.
unsafe impl Send for PropertyId {}
unsafe impl Sync for PropertyId {}

impl PropertyId {
    #[inline]
    pub const fn borrowed(id: &'static str) -> Self {
        let bytes = id.as_bytes();
        // SAFETY: Rust string slices always have a non-null pointer (even when empty).
        let ptr = unsafe { NonNull::new_unchecked(bytes.as_ptr() as *mut u8) };
        PropertyId {
            ptr,
            len_and_tag: bytes.len(),
        }
    }

    #[inline]
    pub fn owned(id: impl Into<String>) -> Self {
        let s: String = id.into();
        if s.is_empty() {
            return Self::borrowed("");
        }
        let boxed: Box<str> = s.into_boxed_str();
        let len = boxed.len();
        debug_assert!(len & PROPERTY_ID_OWNED_TAG == 0);
        let raw = Box::into_raw(boxed) as *mut u8;
        // SAFETY: `Box::into_raw` for a non-empty `Box<str>` is always non-null.
        let ptr = unsafe { NonNull::new_unchecked(raw) };
        PropertyId {
            ptr,
            len_and_tag: len | PROPERTY_ID_OWNED_TAG,
        }
    }

    #[inline]
    fn is_owned(&self) -> bool {
        (self.len_and_tag & PROPERTY_ID_OWNED_TAG) != 0
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len_and_tag & !PROPERTY_ID_OWNED_TAG
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        let len = self.len();
        // SAFETY: `ptr` points to `len` valid UTF-8 bytes that live for `'static`
        // (borrowed) or for the lifetime of `self` (owned `Box<str>`).
        unsafe {
            let bytes = std::slice::from_raw_parts(self.ptr.as_ptr(), len);
            std::str::from_utf8_unchecked(bytes)
        }
    }

    /// Fast string equality: rejects different lengths without dereferencing `ptr`,
    /// accepts identical `&'static str` pointers in 1 cycle, and only scans bytes on
    /// same-length distinct pointers.
    #[inline]
    pub fn fast_eq_str(&self, other: &str) -> bool {
        let len = self.len();
        if len != other.len() {
            return false;
        }
        if std::ptr::eq(self.ptr.as_ptr(), other.as_ptr()) {
            return true;
        }
        // SAFETY: `ptr` is valid for `len` bytes.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), len) == other.as_bytes() }
    }
}

impl Clone for PropertyId {
    #[inline]
    fn clone(&self) -> Self {
        if !self.is_owned() {
            PropertyId {
                ptr: self.ptr,
                len_and_tag: self.len_and_tag,
            }
        } else {
            Self::owned(self.as_str().to_owned())
        }
    }
}

impl Drop for PropertyId {
    #[inline]
    fn drop(&mut self) {
        if self.is_owned() {
            let len = self.len();
            // SAFETY: Owned `PropertyId` was created from `Box::into_raw(Box<str>)` with
            // exact byte length `len` (> 0).
            unsafe {
                let raw_slice = std::ptr::slice_from_raw_parts_mut(self.ptr.as_ptr(), len);
                let _ = Box::from_raw(raw_slice as *mut str);
            }
        }
    }
}

impl fmt::Debug for PropertyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PropertyId").field(&self.as_str()).finish()
    }
}

impl PartialEq for PropertyId {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.fast_eq_str(other.as_str())
    }
}

impl Eq for PropertyId {}

impl Hash for PropertyId {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Must hash identically to `str` to satisfy `Borrow<str>`.
        self.as_str().hash(state);
    }
}

impl PartialEq<str> for PropertyId {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.fast_eq_str(other)
    }
}

impl PartialEq<&str> for PropertyId {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.fast_eq_str(other)
    }
}

impl std::borrow::Borrow<str> for PropertyId {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<&'static str> for PropertyId {
    #[inline]
    fn from(s: &'static str) -> Self {
        PropertyId::borrowed(s)
    }
}

impl From<String> for PropertyId {
    #[inline]
    fn from(s: String) -> Self {
        PropertyId::owned(s)
    }
}

impl From<PropertyId> for String {
    #[inline]
    fn from(id: PropertyId) -> Self {
        id.as_str().to_owned()
    }
}

impl fmt::Display for PropertyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

pub trait IPropertyValueProxy: Send + Sync {
    fn resolve_value(&self, property_id: &str) -> Option<Arc<dyn Any + Send + Sync>>;
}

const INLINE_CAPACITY: usize = 16;
const INLINE_ALIGN: usize = 8;

#[repr(C, align(8))]
struct InlineBuf(UnsafeCell<[MaybeUninit<u8>; INLINE_CAPACITY]>);

struct InlineVTable {
    type_id: TypeId,
    as_any: unsafe fn(&InlineBuf) -> &dyn Any,
    clone_buf: unsafe fn(&InlineBuf) -> InlineBuf,
    drop_buf: unsafe fn(&mut InlineBuf),
    to_arc_any: unsafe fn(&InlineBuf) -> Arc<dyn Any + Send + Sync>,
}

struct InlineCopyVTable {
    type_id: TypeId,
    as_any: unsafe fn(&InlineBuf) -> &dyn Any,
    clone_buf: unsafe fn(&InlineBuf) -> InlineBuf,
    to_arc_any: unsafe fn(&InlineBuf) -> Arc<dyn Any + Send + Sync>,
}

const fn can_inline<T: 'static>() -> bool {
    std::mem::size_of::<T>() <= INLINE_CAPACITY && std::mem::align_of::<T>() <= INLINE_ALIGN
}

/// Type-erased inline storage for `!needs_drop` values up to 16 bytes with alignment `<= 8`
/// (all ELK enums, `EnumSet<T>`, `KVector`, etc.). Has no `Drop` implementation, avoiding
/// vtable dereferences on destruction.
pub struct InlineCopyValue {
    vtable: &'static InlineCopyVTable,
    buf: InlineBuf,
}

// SAFETY: `InlineCopyValue::new_unchecked` requires `T: Send + Sync + 'static`, and
// `InlineCopyValue` exclusively owns the stored `T`.
unsafe impl Send for InlineCopyValue {}
unsafe impl Sync for InlineCopyValue {}

impl InlineCopyValue {
    #[inline]
    fn vtable_of<T: Clone + Send + Sync + 'static>() -> &'static InlineCopyVTable {
        unsafe fn as_any_impl<T: 'static>(buf: &InlineBuf) -> &dyn Any {
            // SAFETY: `buf` holds an initialized `T` with `size <= 16, align <= 8`,
            // wrapped in `UnsafeCell` to preserve interior-mutability provenance.
            &*buf.0.get().cast::<T>()
        }
        unsafe fn clone_buf_impl<T: Clone + 'static>(buf: &InlineBuf) -> InlineBuf {
            let cloned: T = (&*buf.0.get().cast::<T>()).clone();
            let mut dst = InlineBuf(UnsafeCell::new([MaybeUninit::uninit(); INLINE_CAPACITY]));
            dst.0.get_mut().as_mut_ptr().cast::<T>().write(cloned);
            dst
        }
        unsafe fn to_arc_any_impl<T: Clone + Send + Sync + 'static>(
            buf: &InlineBuf,
        ) -> Arc<dyn Any + Send + Sync> {
            let cloned: T = (&*buf.0.get().cast::<T>()).clone();
            Arc::new(cloned)
        }
        const {
            &InlineCopyVTable {
                type_id: TypeId::of::<T>(),
                as_any: as_any_impl::<T>,
                clone_buf: clone_buf_impl::<T>,
                to_arc_any: to_arc_any_impl::<T>,
            }
        }
    }

    /// # Safety
    /// Caller must ensure `can_inline::<T>()` and `!std::mem::needs_drop::<T>()`.
    #[inline]
    unsafe fn new_unchecked<T: Clone + Send + Sync + 'static>(value: T) -> Self {
        debug_assert!(can_inline::<T>() && !std::mem::needs_drop::<T>());
        let vtable = Self::vtable_of::<T>();
        let mut buf = InlineBuf(UnsafeCell::new([MaybeUninit::uninit(); INLINE_CAPACITY]));
        buf.0.get_mut().as_mut_ptr().cast::<T>().write(value);
        InlineCopyValue { vtable, buf }
    }

    #[inline]
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        if !const { can_inline::<T>() && !std::mem::needs_drop::<T>() } {
            return None;
        }
        if self.vtable.type_id == TypeId::of::<T>() {
            // SAFETY: Verified exact `TypeId` match with stored `T`; `UnsafeCell` preserves
            // interior-mutability provenance if `T` is `!Freeze`.
            Some(unsafe { &*self.buf.0.get().cast::<T>() })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_any(&self) -> &dyn Any {
        // SAFETY: `self.buf` contains an initialized value matching `self.vtable`.
        unsafe { (self.vtable.as_any)(&self.buf) }
    }

    #[inline]
    pub fn to_arc_any(&self) -> Arc<dyn Any + Send + Sync> {
        // SAFETY: `self.buf` contains an initialized value matching `self.vtable`.
        unsafe { (self.vtable.to_arc_any)(&self.buf) }
    }
}

impl Clone for InlineCopyValue {
    #[inline]
    fn clone(&self) -> Self {
        // SAFETY: `self.buf` contains an initialized value matching `self.vtable`.
        let buf = unsafe { (self.vtable.clone_buf)(&self.buf) };
        InlineCopyValue {
            vtable: self.vtable,
            buf,
        }
    }
}

/// Type-erased inline storage for drop-needing `Clone + Send + Sync + 'static` values
/// up to 16 bytes with alignment `<= 8` (e.g. `Origin`, `Arc<Mutex<...>>`, `Option<Arc<...>>`,
/// plus `String`/`Vec` on 32-bit `wasm32`) with zero heap allocation.
///
/// The backing bytes live inside `UnsafeCell` so `!Freeze` interior-mutable `T: Send + Sync`
/// values can be soundly accessed through `&T` returned by `downcast_ref` / `as_any`.
pub struct InlineValue {
    vtable: &'static InlineVTable,
    buf: InlineBuf,
}

// SAFETY: `InlineValue::new_unchecked` requires `T: Send + Sync + 'static`, and `InlineValue`
// exclusively owns the stored `T`.
unsafe impl Send for InlineValue {}
unsafe impl Sync for InlineValue {}

impl InlineValue {
    #[inline]
    fn vtable_of<T: Clone + Send + Sync + 'static>() -> &'static InlineVTable {
        unsafe fn as_any_impl<T: 'static>(buf: &InlineBuf) -> &dyn Any {
            // SAFETY: `buf` holds an initialized `T` with `size <= 16, align <= 8`,
            // wrapped in `UnsafeCell` to preserve interior-mutability provenance.
            &*buf.0.get().cast::<T>()
        }
        unsafe fn clone_buf_impl<T: Clone + 'static>(buf: &InlineBuf) -> InlineBuf {
            // Clone first so any panic in `T::clone` leaves no partially initialized buffer.
            let cloned: T = (&*buf.0.get().cast::<T>()).clone();
            let mut dst = InlineBuf(UnsafeCell::new([MaybeUninit::uninit(); INLINE_CAPACITY]));
            dst.0.get_mut().as_mut_ptr().cast::<T>().write(cloned);
            dst
        }
        unsafe fn drop_buf_impl<T: 'static>(buf: &mut InlineBuf) {
            std::ptr::drop_in_place(buf.0.get_mut().as_mut_ptr().cast::<T>());
        }
        unsafe fn to_arc_any_impl<T: Clone + Send + Sync + 'static>(
            buf: &InlineBuf,
        ) -> Arc<dyn Any + Send + Sync> {
            let cloned: T = (&*buf.0.get().cast::<T>()).clone();
            Arc::new(cloned)
        }
        const {
            &InlineVTable {
                type_id: TypeId::of::<T>(),
                as_any: as_any_impl::<T>,
                clone_buf: clone_buf_impl::<T>,
                drop_buf: drop_buf_impl::<T>,
                to_arc_any: to_arc_any_impl::<T>,
            }
        }
    }

    /// # Safety
    /// Caller must ensure `can_inline::<T>()` and `std::mem::needs_drop::<T>()`.
    #[inline]
    unsafe fn new_unchecked<T: Clone + Send + Sync + 'static>(value: T) -> Self {
        debug_assert!(can_inline::<T>() && std::mem::needs_drop::<T>());
        let vtable = Self::vtable_of::<T>();
        let mut buf = InlineBuf(UnsafeCell::new([MaybeUninit::uninit(); INLINE_CAPACITY]));
        buf.0.get_mut().as_mut_ptr().cast::<T>().write(value);
        InlineValue { vtable, buf }
    }

    #[inline]
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        if !const { can_inline::<T>() && std::mem::needs_drop::<T>() } {
            return None;
        }
        if self.vtable.type_id == TypeId::of::<T>() {
            // SAFETY: Verified exact `TypeId` match with stored `T`; `UnsafeCell` preserves
            // interior-mutability provenance if `T` is `!Freeze`.
            Some(unsafe { &*self.buf.0.get().cast::<T>() })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_any(&self) -> &dyn Any {
        // SAFETY: `self.buf` contains an initialized value matching `self.vtable`.
        unsafe { (self.vtable.as_any)(&self.buf) }
    }

    #[inline]
    pub fn to_arc_any(&self) -> Arc<dyn Any + Send + Sync> {
        // SAFETY: `self.buf` contains an initialized value matching `self.vtable`.
        unsafe { (self.vtable.to_arc_any)(&self.buf) }
    }
}

impl Clone for InlineValue {
    #[inline]
    fn clone(&self) -> Self {
        // SAFETY: `self.buf` contains an initialized value matching `self.vtable`.
        let buf = unsafe { (self.vtable.clone_buf)(&self.buf) };
        InlineValue {
            vtable: self.vtable,
            buf,
        }
    }
}

impl Drop for InlineValue {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `self.buf` contains an initialized value matching `self.vtable`,
        // and `drop` runs exactly once.
        unsafe { (self.vtable.drop_buf)(&mut self.buf) };
    }
}

#[derive(Clone)]
pub enum PropertyValue {
    Bool(bool),
    Int(i32),
    Usize(usize),
    Float(f64),
    InlineCopy(InlineCopyValue),
    Inline(InlineValue),
    Resolved(Arc<dyn Any + Send + Sync>),
    Proxy(Arc<dyn IPropertyValueProxy>),
}

impl PropertyValue {
    #[inline]
    pub fn from_value<T: Clone + Send + Sync + 'static>(value: T) -> Self {
        let tid = TypeId::of::<T>();
        if tid == TypeId::of::<bool>() {
            if let Some(&v) = (&value as &dyn Any).downcast_ref::<bool>() {
                return PropertyValue::Bool(v);
            }
        } else if tid == TypeId::of::<i32>() {
            if let Some(&v) = (&value as &dyn Any).downcast_ref::<i32>() {
                return PropertyValue::Int(v);
            }
        } else if tid == TypeId::of::<usize>() {
            if let Some(&v) = (&value as &dyn Any).downcast_ref::<usize>() {
                return PropertyValue::Usize(v);
            }
        } else if tid == TypeId::of::<f64>() {
            if let Some(&v) = (&value as &dyn Any).downcast_ref::<f64>() {
                return PropertyValue::Float(v);
            }
        }
        if const { can_inline::<T>() } {
            if const { !std::mem::needs_drop::<T>() } {
                // SAFETY: `can_inline::<T>()` and `!needs_drop::<T>()` verified at compile time.
                return PropertyValue::InlineCopy(unsafe { InlineCopyValue::new_unchecked(value) });
            }
            // SAFETY: `can_inline::<T>()` verified at compile time.
            return PropertyValue::Inline(unsafe { InlineValue::new_unchecked(value) });
        }
        PropertyValue::Resolved(Arc::new(value))
    }

    #[inline]
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        let tid = TypeId::of::<T>();
        if tid == TypeId::of::<bool>() {
            return match self {
                PropertyValue::Bool(v) => (v as &dyn Any).downcast_ref::<T>(),
                PropertyValue::Resolved(arc) => (**arc).downcast_ref::<T>(),
                _ => None,
            };
        }
        if tid == TypeId::of::<i32>() {
            return match self {
                PropertyValue::Int(v) => (v as &dyn Any).downcast_ref::<T>(),
                PropertyValue::Resolved(arc) => (**arc).downcast_ref::<T>(),
                _ => None,
            };
        }
        if tid == TypeId::of::<usize>() {
            return match self {
                PropertyValue::Usize(v) => (v as &dyn Any).downcast_ref::<T>(),
                PropertyValue::Resolved(arc) => (**arc).downcast_ref::<T>(),
                _ => None,
            };
        }
        if tid == TypeId::of::<f64>() {
            return match self {
                PropertyValue::Float(v) => (v as &dyn Any).downcast_ref::<T>(),
                PropertyValue::Resolved(arc) => (**arc).downcast_ref::<T>(),
                _ => None,
            };
        }
        match self {
            PropertyValue::InlineCopy(inline) => inline.downcast_ref::<T>(),
            PropertyValue::Inline(inline) => inline.downcast_ref::<T>(),
            PropertyValue::Resolved(arc) => (**arc).downcast_ref::<T>(),
            _ => None,
        }
    }

    #[inline]
    pub fn as_resolved_any(&self) -> Option<&dyn Any> {
        match self {
            PropertyValue::Bool(v) => Some(v),
            PropertyValue::Int(v) => Some(v),
            PropertyValue::Usize(v) => Some(v),
            PropertyValue::Float(v) => Some(v),
            PropertyValue::InlineCopy(inline) => Some(inline.as_any()),
            PropertyValue::Inline(inline) => Some(inline.as_any()),
            PropertyValue::Resolved(arc) => Some(arc.as_ref()),
            PropertyValue::Proxy(_) => None,
        }
    }

    pub fn to_resolved_arc(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        match self {
            PropertyValue::Bool(v) => Some(Arc::new(*v)),
            PropertyValue::Int(v) => Some(Arc::new(*v)),
            PropertyValue::Usize(v) => Some(Arc::new(*v)),
            PropertyValue::Float(v) => Some(Arc::new(*v)),
            PropertyValue::InlineCopy(inline) => Some(inline.to_arc_any()),
            PropertyValue::Inline(inline) => Some(inline.to_arc_any()),
            PropertyValue::Resolved(arc) => Some(arc.clone()),
            PropertyValue::Proxy(_) => None,
        }
    }

    #[inline]
    pub fn is_proxy(&self) -> bool {
        matches!(self, PropertyValue::Proxy(_))
    }

    #[inline]
    pub fn is_resolved(&self) -> bool {
        !self.is_proxy()
    }
}

#[derive(Clone)]
pub enum Bound<T> {
    NegativeInfinity,
    PositiveInfinity,
    Value(T),
}

impl<T> Bound<T> {
    pub fn negative_infinity() -> Self {
        Bound::NegativeInfinity
    }

    pub fn positive_infinity() -> Self {
        Bound::PositiveInfinity
    }
}

impl<T: PartialOrd> Bound<T> {
    pub fn compare(&self, value: &T) -> std::cmp::Ordering {
        match self {
            Bound::NegativeInfinity => std::cmp::Ordering::Less,
            Bound::PositiveInfinity => std::cmp::Ordering::Greater,
            Bound::Value(bound) => bound
                .partial_cmp(value)
                .unwrap_or(std::cmp::Ordering::Equal),
        }
    }
}

impl<T: fmt::Display> fmt::Display for Bound<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Bound::NegativeInfinity => write!(f, "-inf"),
            Bound::PositiveInfinity => write!(f, "+inf"),
            Bound::Value(value) => write!(f, "{value}"),
        }
    }
}

pub struct Property<T: Clone + Send + Sync + 'static> {
    id: PropertyId,
    default_value: Option<T>,
    lower_bound: Bound<T>,
    upper_bound: Bound<T>,
    clone_verified: AtomicBool,
}

impl<T: Clone + Send + Sync + 'static> Property<T> {
    pub fn new(id: &'static str) -> Self {
        Property {
            id: PropertyId::borrowed(id),
            default_value: None,
            lower_bound: Bound::negative_infinity(),
            upper_bound: Bound::positive_infinity(),
            clone_verified: AtomicBool::new(false),
        }
    }

    pub fn with_default(id: &'static str, default_value: T) -> Self {
        let mut property = Property::new(id);
        property.default_value = Some(default_value);
        property
    }

    pub fn new_owned(id: impl Into<String>) -> Self {
        Property {
            id: PropertyId::owned(id),
            default_value: None,
            lower_bound: Bound::negative_infinity(),
            upper_bound: Bound::positive_infinity(),
            clone_verified: AtomicBool::new(false),
        }
    }

    pub fn with_default_owned(id: impl Into<String>, default_value: T) -> Self {
        let mut property = Property::new_owned(id);
        property.default_value = Some(default_value);
        property
    }

    pub fn from_property(other: &Property<T>, default_value: T) -> Self {
        Property {
            id: other.id.clone(),
            default_value: Some(default_value),
            lower_bound: Bound::negative_infinity(),
            upper_bound: Bound::positive_infinity(),
            clone_verified: AtomicBool::new(other.clone_verified.load(Ordering::Relaxed)),
        }
    }

    pub fn with_default_and_lower(
        id: &'static str,
        default_value: T,
        lower_bound: Bound<T>,
    ) -> Self {
        let mut property = Property::with_default(id, default_value);
        property.lower_bound = lower_bound;
        property
    }

    pub fn with_default_and_bounds(
        id: &'static str,
        default_value: T,
        lower_bound: Bound<T>,
        upper_bound: Bound<T>,
    ) -> Self {
        let mut property = Property::with_default_and_lower(id, default_value, lower_bound);
        property.upper_bound = upper_bound;
        property
    }

    #[inline]
    pub fn id(&self) -> &str {
        self.id.as_str()
    }

    /// Get a cloned PropertyId (cheap 2-word copy for static keys).
    #[inline]
    pub fn id_key(&self) -> PropertyId {
        self.id.clone()
    }

    /// Returns a cloned copy of the property's default value.
    ///
    /// Verifies that `T` is registered with [`ElkReflect::register_clone`] on first call
    /// (panicking identically to `ElkReflect::clone_value` if unregistered) and caches the
    /// verification so subsequent lookups clone `T` directly without acquiring registry locks.
    #[inline]
    pub fn get_default(&self) -> Option<T> {
        let value = self.default_value.as_ref()?;
        if !self.clone_verified.load(Ordering::Relaxed) {
            if !ElkReflect::has_clone::<T>() {
                panic!(
                    "Couldn't clone property '{}'. Make sure its type is registered with ElkReflect.",
                    self.id
                );
            }
            self.clone_verified.store(true, Ordering::Relaxed);
        }
        Some(value.clone())
    }

    pub fn get_lower_bound(&self) -> &Bound<T> {
        &self.lower_bound
    }

    pub fn get_upper_bound(&self) -> &Bound<T> {
        &self.upper_bound
    }

    #[inline]
    pub fn is_cloneable(&self) -> bool {
        if self.clone_verified.load(Ordering::Relaxed) {
            return true;
        }
        if ElkReflect::has_clone::<T>() {
            self.clone_verified.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    }
}

impl<T: Clone + Send + Sync + 'static> fmt::Debug for Property<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Property").field("id", &self.id).finish()
    }
}

impl<T: Clone + Send + Sync + 'static> fmt::Display for Property<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.id)
    }
}

impl<T: Clone + Send + Sync + 'static> PartialEq for Property<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T: Clone + Send + Sync + 'static> Eq for Property<T> {}

impl<T: Clone + Send + Sync + 'static> Hash for Property<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

/// Threshold above which `PropertyStorage::Small` promotes to a heap `FxHashMap`.
const SMALL_PROMOTE_THRESHOLD: usize = 8;

#[derive(Clone)]
enum PropertyStorage {
    Empty,
    One(PropertyId, PropertyValue),
    Small(Vec<(PropertyId, PropertyValue)>),
    Map(Box<FxHashMap<PropertyId, PropertyValue>>),
}

pub enum PropertyIter<'a> {
    Empty,
    One(Option<(&'a PropertyId, &'a PropertyValue)>),
    Small(std::slice::Iter<'a, (PropertyId, PropertyValue)>),
    Map(std::collections::hash_map::Iter<'a, PropertyId, PropertyValue>),
}

impl<'a> Iterator for PropertyIter<'a> {
    type Item = (&'a PropertyId, &'a PropertyValue);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            PropertyIter::Empty => None,
            PropertyIter::One(slot) => slot.take(),
            PropertyIter::Small(iter) => iter.next().map(|(k, v)| (k, v)),
            PropertyIter::Map(iter) => iter.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl ExactSizeIterator for PropertyIter<'_> {
    #[inline]
    fn len(&self) -> usize {
        match self {
            PropertyIter::Empty => 0,
            PropertyIter::One(slot) => usize::from(slot.is_some()),
            PropertyIter::Small(iter) => iter.len(),
            PropertyIter::Map(iter) => iter.len(),
        }
    }
}

#[derive(Clone)]
pub struct MapPropertyHolder {
    storage: PropertyStorage,
}

impl MapPropertyHolder {
    #[inline]
    pub const fn new() -> Self {
        MapPropertyHolder {
            storage: PropertyStorage::Empty,
        }
    }

    #[inline]
    fn insert_entry(&mut self, key: PropertyId, value: PropertyValue) {
        match &mut self.storage {
            PropertyStorage::Empty => {
                self.storage = PropertyStorage::One(key, value);
            }
            PropertyStorage::One(k0, v0) => {
                if k0.fast_eq_str(key.as_str()) {
                    *v0 = value;
                    return;
                }
                let prev = std::mem::replace(&mut self.storage, PropertyStorage::Empty);
                let PropertyStorage::One(k0, v0) = prev else {
                    unreachable!();
                };
                let mut entries = Vec::with_capacity(4);
                entries.push((k0, v0));
                entries.push((key, value));
                self.storage = PropertyStorage::Small(entries);
            }
            PropertyStorage::Small(entries) => {
                let key_str = key.as_str();
                for (k, v) in entries.iter_mut() {
                    if k.fast_eq_str(key_str) {
                        *v = value;
                        return;
                    }
                }
                if entries.len() < SMALL_PROMOTE_THRESHOLD {
                    entries.push((key, value));
                } else {
                    let prev = std::mem::replace(&mut self.storage, PropertyStorage::Empty);
                    let PropertyStorage::Small(entries) = prev else {
                        unreachable!();
                    };
                    let mut map =
                        FxHashMap::with_capacity_and_hasher(entries.len() + 1, Default::default());
                    for (k, v) in entries {
                        map.insert(k, v);
                    }
                    map.insert(key, value);
                    self.storage = PropertyStorage::Map(Box::new(map));
                }
            }
            PropertyStorage::Map(map) => {
                map.insert(key, value);
            }
        }
    }

    #[inline]
    fn remove_key(&mut self, key: &str) {
        match &mut self.storage {
            PropertyStorage::Empty => {}
            PropertyStorage::One(k0, _) => {
                if k0.fast_eq_str(key) {
                    self.storage = PropertyStorage::Empty;
                }
            }
            PropertyStorage::Small(entries) => {
                if let Some(pos) = entries.iter().position(|(k, _)| k.fast_eq_str(key)) {
                    entries.swap_remove(pos);
                    if entries.is_empty() {
                        self.storage = PropertyStorage::Empty;
                    } else if entries.len() == 1 {
                        let prev = std::mem::replace(&mut self.storage, PropertyStorage::Empty);
                        let PropertyStorage::Small(mut entries) = prev else {
                            unreachable!();
                        };
                        let (k0, v0) = entries.pop().unwrap();
                        self.storage = PropertyStorage::One(k0, v0);
                    }
                }
            }
            PropertyStorage::Map(map) => {
                map.remove(key);
                if map.is_empty() {
                    self.storage = PropertyStorage::Empty;
                }
            }
        }
    }

    #[inline]
    pub fn set_property<T: Clone + Send + Sync + 'static>(
        &mut self,
        property: &Property<T>,
        value: Option<T>,
    ) -> &mut Self {
        match value {
            Some(value) => {
                self.insert_entry(property.id_key(), PropertyValue::from_value(value));
            }
            None => {
                self.remove_key(property.id());
            }
        }
        self
    }

    #[inline]
    pub fn set_property_value(
        &mut self,
        property_id: PropertyId,
        value: PropertyValue,
    ) -> &mut Self {
        self.insert_entry(property_id, value);
        self
    }

    pub fn set_property_proxy(
        &mut self,
        property_id: impl Into<String>,
        proxy: Arc<dyn IPropertyValueProxy>,
    ) -> &mut Self {
        self.insert_entry(PropertyId::owned(property_id), PropertyValue::Proxy(proxy));
        self
    }

    pub fn set_property_any(
        &mut self,
        property_id: impl Into<String>,
        value: Option<Arc<dyn Any + Send + Sync>>,
    ) -> &mut Self {
        match value {
            Some(value) => {
                self.insert_entry(
                    PropertyId::owned(property_id),
                    PropertyValue::Resolved(value),
                );
            }
            None => {
                let key: String = property_id.into();
                self.remove_key(key.as_str());
            }
        }
        self
    }

    pub fn set_property_any_id(
        &mut self,
        property_id: PropertyId,
        value: Option<Arc<dyn Any + Send + Sync>>,
    ) -> &mut Self {
        match value {
            Some(value) => {
                self.insert_entry(property_id, PropertyValue::Resolved(value));
            }
            None => {
                self.remove_key(property_id.as_str());
            }
        }
        self
    }

    /// Property getter with proxy-resolution caching and default-caching.
    /// Use only in JSON import/export paths where proxy caching matters.
    pub fn get_property_cached<T: Clone + Send + Sync + 'static>(
        &mut self,
        property: &Property<T>,
    ) -> Option<T> {
        let proxy_to_resolve = match self.get_value(property.id()) {
            Some(PropertyValue::Proxy(proxy)) => Some(proxy.clone()),
            Some(value) => {
                return value.downcast_ref::<T>().cloned();
            }
            None => None,
        };

        if let Some(proxy) = proxy_to_resolve {
            if let Some(resolved) = proxy.resolve_value(property.id()) {
                let typed_ref = (*resolved).downcast_ref::<T>()?.clone();
                self.insert_entry(property.id_key(), PropertyValue::Resolved(resolved));
                return Some(typed_ref);
            }
        }

        let default_value = property.get_default();
        if property.is_cloneable() {
            if let Some(default_value) = default_value.clone() {
                self.set_property(property, Some(default_value));
            }
        }
        default_value
    }

    /// Primary property getter — read-only, no mutation, no caching.
    /// Safe for use in `&self` contexts. By layout time all proxies are resolved.
    #[inline]
    pub fn get_property<T: Clone + Send + Sync + 'static>(
        &self,
        property: &Property<T>,
    ) -> Option<T> {
        if let Some(value) = self.get_value(property.id()) {
            if let PropertyValue::Proxy(proxy) = value {
                if let Some(resolved) = proxy.resolve_value(property.id()) {
                    return (*resolved).downcast_ref::<T>().cloned();
                }
            } else {
                return value.downcast_ref::<T>().cloned();
            }
        }
        property.get_default()
    }

    #[inline]
    pub fn get_value(&self, property_id: &str) -> Option<&PropertyValue> {
        match &self.storage {
            PropertyStorage::Empty => None,
            PropertyStorage::One(k, v) => {
                if k.fast_eq_str(property_id) {
                    Some(v)
                } else {
                    None
                }
            }
            PropertyStorage::Small(entries) => {
                for (k, v) in entries {
                    if k.fast_eq_str(property_id) {
                        return Some(v);
                    }
                }
                None
            }
            PropertyStorage::Map(map) => map.get(property_id),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        matches!(self.storage, PropertyStorage::Empty)
    }

    #[inline]
    pub fn len(&self) -> usize {
        match &self.storage {
            PropertyStorage::Empty => 0,
            PropertyStorage::One(_, _) => 1,
            PropertyStorage::Small(entries) => entries.len(),
            PropertyStorage::Map(map) => map.len(),
        }
    }

    #[inline]
    pub fn has_property<T: Clone + Send + Sync + 'static>(&self, property: &Property<T>) -> bool {
        self.has_property_id(property.id())
    }

    #[inline]
    pub fn has_property_id(&self, property_id: &str) -> bool {
        self.get_value(property_id).is_some()
    }

    pub fn copy_properties(&mut self, other: &MapPropertyHolder) -> &mut Self {
        if other.is_empty() {
            return self;
        }
        if self.is_empty() {
            self.storage = other.storage.clone();
            return self;
        }
        for (k, v) in other.iter() {
            self.insert_entry(k.clone(), v.clone());
        }
        self
    }

    #[inline]
    pub fn iter(&self) -> PropertyIter<'_> {
        match &self.storage {
            PropertyStorage::Empty => PropertyIter::Empty,
            PropertyStorage::One(k, v) => PropertyIter::One(Some((k, v))),
            PropertyStorage::Small(entries) => PropertyIter::Small(entries.iter()),
            PropertyStorage::Map(map) => PropertyIter::Map(map.iter()),
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.storage = PropertyStorage::Empty;
    }
}

impl<'a> IntoIterator for &'a MapPropertyHolder {
    type Item = (&'a PropertyId, &'a PropertyValue);
    type IntoIter = PropertyIter<'a>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Default for MapPropertyHolder {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum GraphFeature {
    SelfLoops,
    InsideSelfLoops,
    MultiEdges,
    EdgeLabels,
    Ports,
    Compound,
    Clusters,
    Disconnected,
}

impl GraphFeature {
    pub fn description(&self) -> &'static str {
        match self {
            GraphFeature::SelfLoops => "Edges connecting a node with itself.",
            GraphFeature::InsideSelfLoops => "Self-loops routed through a node instead of around it.",
            GraphFeature::MultiEdges => "Multiple edges with the same source and target node.",
            GraphFeature::EdgeLabels => "Labels that are associated with edges.",
            GraphFeature::Ports => "Edges are connected to nodes over ports.",
            GraphFeature::Compound => {
                "Edges that connect nodes from different hierarchy levels and are incident to compound nodes."
            }
            GraphFeature::Clusters => {
                "Edges that connect nodes from different clusters, but not the cluster parent nodes."
            }
            GraphFeature::Disconnected => "Multiple connected components.",
        }
    }
}

pub struct PropertyHolderComparator<T: Ord + Clone + Send + Sync + 'static> {
    property: Property<T>,
}

impl<T: Ord + Clone + Send + Sync + 'static> PropertyHolderComparator<T> {
    pub fn with(property: &Property<T>) -> Self {
        PropertyHolderComparator {
            property: Property::from_property(property, property.get_default().expect("default")),
        }
    }

    pub fn compare(
        &self,
        holder1: &mut MapPropertyHolder,
        holder2: &mut MapPropertyHolder,
    ) -> std::cmp::Ordering {
        let p1 = holder1.get_property(&self.property);
        let p2 = holder2.get_property(&self.property);
        match (p1, p2) {
            (Some(v1), Some(v2)) => v1.cmp(&v2),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn compact_property_id_size_and_semantics() {
        assert_eq!(std::mem::size_of::<PropertyId>(), 2 * std::mem::size_of::<usize>());

        let borrowed = PropertyId::borrowed("org.eclipse.elk.direction");
        let owned = PropertyId::owned("org.eclipse.elk.direction");
        let empty_owned = PropertyId::owned(String::new());

        assert!(!borrowed.is_owned());
        assert!(owned.is_owned());
        assert!(!empty_owned.is_owned());
        assert_eq!(borrowed, owned);
        assert_eq!(borrowed, "org.eclipse.elk.direction");
        assert_eq!(owned, "org.eclipse.elk.direction");
        assert_eq!(empty_owned.as_str(), "");

        fn hash_of<T: Hash + ?Sized>(v: &T) -> u64 {
            let mut h = DefaultHasher::new();
            v.hash(&mut h);
            h.finish()
        }
        assert_eq!(hash_of(&borrowed), hash_of("org.eclipse.elk.direction"));
        assert_eq!(hash_of(&owned), hash_of("org.eclipse.elk.direction"));

        let borrowed_clone = borrowed.clone();
        let owned_clone = owned.clone();
        assert_eq!(borrowed_clone, owned_clone);
    }

    #[derive(Clone)]
    struct DropCounter {
        count: Arc<AtomicUsize>,
        tag: u64,
    }

    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct BigPayload([u64; 4]);

    #[test]
    fn inline_value_handles_copy_drop_zst_and_oversized_types() {
        assert!(can_inline::<()>());
        assert!(can_inline::<bool>());
        assert!(can_inline::<f64>());
        assert!(can_inline::<(f64, f64)>());
        assert!(can_inline::<DropCounter>());
        assert!(!can_inline::<BigPayload>());
        assert!(!can_inline::<String>());

        let p_zst: Property<()> = Property::new("p.zst");
        let p_f64: Property<f64> = Property::new("p.f64");
        let p_drop: Property<DropCounter> = Property::new("p.drop");
        let p_big: Property<BigPayload> = Property::new("p.big");

        let drops = Arc::new(AtomicUsize::new(0));
        {
            let mut holder = MapPropertyHolder::new();
            holder.set_property(&p_zst, Some(()));
            holder.set_property(&p_f64, Some(42.5));
            holder.set_property(
                &p_drop,
                Some(DropCounter {
                    count: drops.clone(),
                    tag: 7,
                }),
            );
            holder.set_property(&p_big, Some(BigPayload([1, 2, 3, 4])));

            assert!(matches!(
                holder.get_value(p_f64.id()),
                Some(PropertyValue::Float(_))
            ));
            assert!(matches!(
                holder.get_value(p_zst.id()),
                Some(PropertyValue::InlineCopy(_))
            ));
            assert!(matches!(
                holder.get_value(p_drop.id()),
                Some(PropertyValue::Inline(_))
            ));
            assert!(matches!(
                holder.get_value(p_big.id()),
                Some(PropertyValue::Resolved(_))
            ));

            assert_eq!(holder.get_property(&p_zst), Some(()));
            assert_eq!(holder.get_property(&p_f64), Some(42.5));
            assert_eq!(holder.get_property(&p_drop).unwrap().tag, 7);
            assert_eq!(holder.get_property(&p_big), Some(BigPayload([1, 2, 3, 4])));

            // `as_resolved_any` exposes `&dyn Any` directly without boxing.
            let any_f64 = holder.get_value(p_f64.id()).unwrap().as_resolved_any().unwrap();
            assert_eq!(any_f64.downcast_ref::<f64>(), Some(&42.5));
            // Wrong type downcast fails safely, including oversized target types.
            assert!(holder.get_value(p_f64.id()).unwrap().downcast_ref::<BigPayload>().is_none());
            assert!(holder.get_value(p_f64.id()).unwrap().downcast_ref::<i32>().is_none());

            // Overwrite drops old inline `DropCounter` cleanly.
            let before = drops.load(Ordering::SeqCst);
            holder.set_property(
                &p_drop,
                Some(DropCounter {
                    count: drops.clone(),
                    tag: 9,
                }),
            );
            assert_eq!(drops.load(Ordering::SeqCst), before + 1);
            assert_eq!(holder.get_property(&p_drop).unwrap().tag, 9);

            // Cloning holder clones inline DropCounter cleanly and drops both on scope exit.
            let cloned = holder.clone();
            assert_eq!(cloned.get_property(&p_drop).unwrap().tag, 9);
        }
        // 1 from get_property temp + 1 from overwrite + 1 from get_property temp + 1 from holder + 1 from cloned + 1 from cloned.get_property temp = 6
        assert_eq!(Arc::strong_count(&drops), 1);
        assert!(drops.load(Ordering::SeqCst) >= 3);
    }

    #[test]
    fn storage_transitions_empty_one_small_map_and_back() {
        let mut holder = MapPropertyHolder::new();
        assert!(holder.is_empty());
        assert_eq!(holder.len(), 0);
        assert_eq!(holder.iter().len(), 0);

        let props: Vec<Property<i32>> = (0..12)
            .map(|i| Property::new_owned(format!("prop.{i}")))
            .collect();

        // Empty -> One
        holder.set_property(&props[0], Some(100));
        assert!(matches!(holder.storage, PropertyStorage::One(_, _)));
        assert_eq!(holder.len(), 1);
        assert_eq!(holder.get_property(&props[0]), Some(100));

        // Overwrite in One stays One
        holder.set_property(&props[0], Some(101));
        assert!(matches!(holder.storage, PropertyStorage::One(_, _)));
        assert_eq!(holder.get_property(&props[0]), Some(101));

        // One -> Small (2..=8)
        for (i, prop) in props.iter().enumerate().take(8).skip(1) {
            holder.set_property(prop, Some(i as i32));
            assert!(matches!(holder.storage, PropertyStorage::Small(_)));
            assert_eq!(holder.len(), i + 1);
        }

        // Small -> Map (9+)
        for (i, prop) in props.iter().enumerate().take(12).skip(8) {
            holder.set_property(prop, Some(i as i32));
            assert!(matches!(holder.storage, PropertyStorage::Map(_)));
            assert_eq!(holder.len(), i + 1);
        }

        for (i, prop) in props.iter().enumerate() {
            let expected = if i == 0 { 101 } else { i as i32 };
            assert_eq!(holder.get_property(prop), Some(expected));
        }
        assert_eq!(holder.iter().count(), 12);

        // Interoperability: set via `set_property_any` (Resolved), read via `get_property`.
        let p_any: Property<f64> = Property::new("prop.any");
        holder.set_property_any(p_any.id(), Some(Arc::new(3.25f64)));
        assert_eq!(holder.get_property(&p_any), Some(3.25));
        holder.set_property_any(p_any.id(), None);
        assert!(!holder.has_property(&p_any));

        // Remove all -> Empty
        for p in &props {
            holder.set_property(p, None);
        }
        assert!(holder.is_empty());
        assert!(matches!(holder.storage, PropertyStorage::Empty));

        // Small -> remove down to 1 shrinks back to One
        holder.set_property(&props[0], Some(1));
        holder.set_property(&props[1], Some(2));
        assert!(matches!(holder.storage, PropertyStorage::Small(_)));
        holder.set_property(&props[0], None);
        assert!(matches!(holder.storage, PropertyStorage::One(_, _)));
        assert_eq!(holder.get_property(&props[1]), Some(2));
    }

    #[test]
    fn copy_properties_merges_across_storage_modes() {
        let p0: Property<i32> = Property::new("p0");
        let p1: Property<i32> = Property::new("p1");
        let p2: Property<i32> = Property::new("p2");

        let mut a = MapPropertyHolder::new();
        let mut b = MapPropertyHolder::new();
        b.set_property(&p0, Some(10));
        b.set_property(&p1, Some(20));

        a.copy_properties(&b);
        assert_eq!(a.len(), 2);
        assert_eq!(a.get_property(&p0), Some(10));
        assert_eq!(a.get_property(&p1), Some(20));

        let mut c = MapPropertyHolder::new();
        c.set_property(&p1, Some(99));
        c.set_property(&p2, Some(30));
        a.copy_properties(&c);
        assert_eq!(a.len(), 3);
        assert_eq!(a.get_property(&p0), Some(10));
        assert_eq!(a.get_property(&p1), Some(99));
        assert_eq!(a.get_property(&p2), Some(30));
    }

    struct InlineAtomic(AtomicUsize);

    impl Clone for InlineAtomic {
        fn clone(&self) -> Self {
            InlineAtomic(AtomicUsize::new(self.0.load(Ordering::Relaxed)))
        }
    }

    #[test]
    fn inline_value_supports_interior_mutability_soundly() {
        assert!(can_inline::<InlineAtomic>());
        let prop: Property<InlineAtomic> = Property::new("p.atomic");
        let mut holder = MapPropertyHolder::new();
        holder.set_property(&prop, Some(InlineAtomic(AtomicUsize::new(10))));

        let val = holder.get_value(prop.id()).unwrap();
        val.downcast_ref::<InlineAtomic>()
            .unwrap()
            .0
            .fetch_add(5, Ordering::Relaxed);
        val.as_resolved_any()
            .unwrap()
            .downcast_ref::<InlineAtomic>()
            .unwrap()
            .0
            .fetch_add(7, Ordering::Relaxed);
        assert_eq!(
            holder.get_property(&prop).unwrap().0.load(Ordering::Relaxed),
            22
        );
    }

    #[test]
    fn unboxed_primitives_and_cross_variant_interop() {
        let p_bool: Property<bool> = Property::new("p.bool");
        let p_int: Property<i32> = Property::new("p.int");
        let p_usize: Property<usize> = Property::new("p.usize");
        let p_f64: Property<f64> = Property::new("p.f64");
        let p_zst: Property<()> = Property::new("p.zst");
        let p_drop: Property<DropCounter> = Property::new("p.drop");

        let drops = Arc::new(AtomicUsize::new(0));
        let mut h = MapPropertyHolder::new();
        h.set_property(&p_bool, Some(true));
        h.set_property(&p_int, Some(-7));
        h.set_property(&p_usize, Some(123));
        h.set_property(&p_f64, Some(2.5));
        h.set_property(&p_zst, Some(()));
        h.set_property(
            &p_drop,
            Some(DropCounter {
                count: drops.clone(),
                tag: 1,
            }),
        );

        assert!(matches!(h.get_value(p_bool.id()), Some(PropertyValue::Bool(true))));
        assert!(matches!(h.get_value(p_int.id()), Some(PropertyValue::Int(-7))));
        assert!(matches!(h.get_value(p_usize.id()), Some(PropertyValue::Usize(123))));
        assert!(matches!(h.get_value(p_f64.id()), Some(PropertyValue::Float(v)) if *v == 2.5));

        assert_eq!(h.get_value(p_bool.id()).unwrap().to_resolved_arc().unwrap().downcast_ref::<bool>(), Some(&true));
        assert_eq!(h.get_value(p_int.id()).unwrap().to_resolved_arc().unwrap().downcast_ref::<i32>(), Some(&-7));
        assert_eq!(h.get_value(p_usize.id()).unwrap().to_resolved_arc().unwrap().downcast_ref::<usize>(), Some(&123));
        assert_eq!(h.get_value(p_f64.id()).unwrap().to_resolved_arc().unwrap().downcast_ref::<f64>(), Some(&2.5));
        assert!(h.get_value(p_zst.id()).unwrap().to_resolved_arc().unwrap().downcast_ref::<()>().is_some());
        assert_eq!(h.get_value(p_drop.id()).unwrap().to_resolved_arc().unwrap().downcast_ref::<DropCounter>().unwrap().tag, 1);

        // Cross-variant downcast mismatches fail cleanly.
        assert!(h.get_value(p_zst.id()).unwrap().downcast_ref::<DropCounter>().is_none());
        assert!(h.get_value(p_drop.id()).unwrap().downcast_ref::<()>().is_none());

        // `set_property_any` interop for bool/i32/usize/f64.
        let mut h2 = MapPropertyHolder::new();
        h2.set_property_any(p_bool.id(), Some(Arc::new(false)));
        h2.set_property_any(p_int.id(), Some(Arc::new(99i32)));
        h2.set_property_any(p_usize.id(), Some(Arc::new(456usize)));
        h2.set_property_any(p_f64.id(), Some(Arc::new(9.5f64)));
        assert_eq!(h2.get_property(&p_bool), Some(false));
        assert_eq!(h2.get_property(&p_int), Some(99));
        assert_eq!(h2.get_property(&p_usize), Some(456));
        assert_eq!(h2.get_property(&p_f64), Some(9.5));
    }
}
