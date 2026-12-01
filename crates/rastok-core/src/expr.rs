//! Rastok expression compilation and evaluation, over core data types.
//!
//! The compiler hands this module expression text and a [`Signature`]; the
//! runtime adapts state and envelopes onto [`Bindings`].  Logical types are
//! owned by [`crate::datatype`], not by the expression engine. Diagnostics
//! and errors are native types; callers adapt them.
//!
//! The admitted subset covers literals, paths, member and index
//! access, arithmetic, comparisons, logic with short-circuit, the
//! ternary, list and map literals, and the `duration`, `timestamp`,
//! `size`, and context-bound `now` functions. Checked `is`/`as` narrowing is
//! a Rastok extension; macros and optional access remain refused explicitly.
//! `now()` is compiled as the reserved `now` binding: the host signature
//! decides where logical time exists, and evaluation never reads a clock.
//!
//! Map iteration and map value ordering are sorted-key — an evaluator
//! guarantee that golden-trace stability relies on.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::borrow::Borrow;
use core::fmt;
use core::ops::Range;

use crate::datatype::{
    DataType, Discriminator, IntegerType, MapType, NarrowingFailure, StructType, TaggedUnionType,
    TypeField, string_fits,
};
use crate::value::Value;

mod equality;
pub use equality::assertion_values_equal;

/// Maximum expression depth, counting the root as one level. The parser's
/// recursion, the parsed tree and the resolved tree use this same bound.
/// Compiler-added conversions count in the resolved tree; plan validation
/// checks it independently before recursive type checking (D-2026-11-14-1).
/// Serialized containment has a separate budget in
/// [`crate::canonical_cbor::MAX_NESTING`].
pub const MAX_EXPRESSION_DEPTH: usize = 128;

/// Names refused explicitly: admitted by full CEL, outside this build.
const UNSUPPORTED_FUNCTIONS: &[&str] = &["exists", "exists_one", "all", "map", "filter"];

/// An evaluator-only value.
///
/// This mirrors [`Value`] only so lazy payload witnesses can occur recursively
/// while evaluating an expression. It is never serialized or stored; every
/// value crossing an evaluator boundary is a core [`Value`].
#[derive(Debug, Clone)]
pub enum EvalValue {
    /// Boolean.
    Bool(bool),
    /// 64-bit signed integer.
    Int(i64),
    /// 64-bit unsigned integer.
    Uint(u64),
    /// IEEE-754 double.
    Double(f64),
    /// UTF-8 string.
    String(String),
    /// Opaque bytes.
    Bytes(Vec<u8>),
    /// Duration in nanoseconds.
    Duration(i64),
    /// UTC instant as normalized seconds and nanoseconds since the Unix epoch.
    Timestamp(crate::time::Timestamp),
    /// Calendar date as days since the Unix epoch.
    Date(i64),
    /// Time of day as nanoseconds since midnight.
    Time(i64),
    /// Zone-less date and time on the same normalized civil carrier.
    TimestampNtz(crate::time::Timestamp),
    /// Calendar interval in canonical components.
    Interval {
        /// Whole months.
        months: i64,
        /// Whole days.
        days: i64,
        /// Remaining nanoseconds.
        nanoseconds: i64,
    },
    /// UUID bytes in network order.
    Uuid([u8; 16]),
    /// The null value.
    Null,
    /// Ordered list; its resolved type, when static, enforces homogeneity.
    List(Vec<EvalValue>),
    /// String-keyed map; `BTreeMap` keeps iteration sorted by key.
    Map(BTreeMap<String, EvalValue>),
    /// Map whose canonical key type is not string.
    KeyedMap(Vec<(EvalValue, EvalValue)>),
    /// Named fields in declaration order — the LOGICAL twin of
    /// [`Value::Struct`] (canonical tag 15, where a map is
    /// 16): the witness that lets a struct cross the expression evaluator —
    /// bindings, locals, ternaries — without silently becoming a
    /// map. The expression surface cannot construct one; it can only carry, access,
    /// and re-emit what the envelope domain handed it.
    Struct(Vec<(String, EvalValue)>),
    /// An exact decimal — `unscaled × 10^(−scale)` — the dynamic
    /// numeric beyond the integer domain (D-2026-08-10-7): at most
    /// 38 significant digits (Arrow decimal128). DOCUMENT-origin
    /// values carry MINIMAL scale (the reader strips trailing
    /// zeros); `decimal("…")` values carry their DECLARED scale
    /// (D-2026-08-13-1) — both fold an integer-representable
    /// written-scale-≤-0 value to the integer domain, which stays
    /// disjoint. No arithmetic —
    /// `variant` is narrowed before use.
    Decimal {
        /// The unscaled coefficient.
        unscaled: i128,
        /// Digits after the point (negative = trailing zeros).
        scale: i32,
    },
    /// One closed enum symbol.
    Enum(String),
    /// One selected structural-union branch.
    StructuralUnion {
        /// Canonical branch index.
        branch: u16,
        /// Selected value.
        value: Box<EvalValue>,
    },
    /// One named tagged-union case.
    TaggedUnion {
        /// Case discriminant.
        case: String,
        /// Closed struct payload.
        payload: Vec<(String, EvalValue)>,
    },
    /// One whole payload, still unmaterialized. The reference keeps join
    /// inputs distinct: demanding `left.data` must never decode `right.data`,
    /// and carrying either witness preserves that exact envelope's physical
    /// representation.
    Payload(PayloadSource),
}

/// Evaluation-local selector of a lazy payload source, not a journal identity.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PayloadSource {
    /// The ordinary single-input `data` binding (or a join's causal base).
    Input,
    /// A join input selected by its declared port name.
    Named(String),
}

impl PartialEq for EvalValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Uint(a), Self::Uint(b)) => a == b,
            // Canonicalized BITS, not IEEE: structural equality must
            // agree with the canonical bytes, or a plan carrying NaN
            // stops equalling itself across the trip while the two
            // zeros collapse despite different bytes.
            (Self::Double(a), Self::Double(b)) => {
                crate::canonical_cbor::CanonicalDouble::new(*a)
                    == crate::canonical_cbor::CanonicalDouble::new(*b)
            }
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Bytes(a), Self::Bytes(b)) => a == b,
            (Self::Duration(a), Self::Duration(b)) => a == b,
            (Self::Timestamp(a), Self::Timestamp(b)) => a == b,
            (Self::Date(a), Self::Date(b)) => a == b,
            (Self::Time(a), Self::Time(b)) => a == b,
            (Self::TimestampNtz(a), Self::TimestampNtz(b)) => a == b,
            (
                Self::Interval {
                    months: a_months,
                    days: a_days,
                    nanoseconds: a_nanoseconds,
                },
                Self::Interval {
                    months: b_months,
                    days: b_days,
                    nanoseconds: b_nanoseconds,
                },
            ) => a_months == b_months && a_days == b_days && a_nanoseconds == b_nanoseconds,
            (Self::Uuid(a), Self::Uuid(b)) => a == b,
            (Self::Null, Self::Null) => true,
            (Self::List(a), Self::List(b)) => a == b,
            (Self::Map(a), Self::Map(b)) => a == b,
            (Self::KeyedMap(a), Self::KeyedMap(b)) => keyed_map_eq(a, b),
            (Self::Map(a), Self::KeyedMap(b)) | (Self::KeyedMap(b), Self::Map(a)) => {
                a.is_empty() && b.is_empty()
            }
            // Fields compare in SORTED order — by name, like the
            // canonical seal, so order is presentation. Sorting
            // (stable) instead of name-lookup keeps `Eq`'s contract
            // total: a malformed duplicate-name struct — refused at
            // every door, but representable — still equals itself.
            (Self::Struct(a), Self::Struct(b)) => struct_fields_eq(a, b, |_, l, r| l == r),
            (
                Self::Decimal { unscaled, scale },
                Self::Decimal {
                    unscaled: other_unscaled,
                    scale: other_scale,
                },
            ) => unscaled == other_unscaled && scale == other_scale,
            (Self::Enum(a), Self::Enum(b)) => a == b,
            (
                Self::StructuralUnion {
                    branch: a_branch,
                    value: a_value,
                },
                Self::StructuralUnion {
                    branch: b_branch,
                    value: b_value,
                },
            ) => a_branch == b_branch && a_value == b_value,
            (
                Self::TaggedUnion {
                    case: a_case,
                    payload: a_payload,
                },
                Self::TaggedUnion {
                    case: b_case,
                    payload: b_payload,
                },
            ) => a_case == b_case && struct_fields_eq(a_payload, b_payload, |_, l, r| l == r),
            (Self::Payload(a), Self::Payload(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for EvalValue {}

impl From<Value> for EvalValue {
    fn from(value: Value) -> Self {
        match value {
            Value::Bool(value) => Self::Bool(value),
            Value::Int(value) => Self::Int(value),
            Value::Uint(value) => Self::Uint(value),
            Value::Double(value) => Self::Double(value),
            Value::String(value) => Self::String(value),
            Value::Bytes(value) => Self::Bytes(value),
            Value::Duration(value) => Self::Duration(value),
            Value::Timestamp(value) => Self::Timestamp(value),
            Value::Date(value) => Self::Date(value),
            Value::Time(value) => Self::Time(value),
            Value::TimestampNtz(value) => Self::TimestampNtz(value),
            Value::Interval {
                months,
                days,
                nanoseconds,
            } => Self::Interval {
                months,
                days,
                nanoseconds,
            },
            Value::Uuid(value) => Self::Uuid(value),
            Value::Null => Self::Null,
            Value::Array(items) => Self::List(items.into_iter().map(Self::from).collect()),
            Value::Map(entries) => {
                let mut mapped = BTreeMap::new();
                for (key, value) in entries {
                    mapped.insert(key, Self::from(value));
                }
                Self::Map(mapped)
            }
            Value::KeyedMap(entries) => Self::KeyedMap(
                entries
                    .into_iter()
                    .map(|(key, value)| (Self::from(key), Self::from(value)))
                    .collect(),
            ),
            Value::Struct(fields) => Self::Struct(
                fields
                    .into_iter()
                    .map(|(name, value)| (name, Self::from(value)))
                    .collect(),
            ),
            Value::Decimal { unscaled, scale } => Self::Decimal { unscaled, scale },
            Value::Enum(symbol) => Self::Enum(symbol),
            Value::StructuralUnion { branch, value } => Self::StructuralUnion {
                branch,
                value: Box::new(Self::from(*value)),
            },
            Value::TaggedUnion(tagged) => Self::TaggedUnion {
                case: tagged.case,
                payload: tagged
                    .payload
                    .into_iter()
                    .map(|(name, value)| (name, Self::from(value)))
                    .collect(),
            },
        }
    }
}

impl EvalValue {
    fn kind_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) | Self::Uint(_) => "integer",
            Self::Double(_) => "double",
            Self::String(_) => "string",
            Self::Bytes(_) => "array<byte>",
            Self::Duration(_) => "duration",
            Self::Timestamp(_) => "timestamp",
            Self::Date(_) => "date",
            Self::Time(_) => "time",
            Self::TimestampNtz(_) => "timestamp_ntz",
            Self::Interval { .. } => "interval",
            Self::Uuid(_) => "uuid",
            Self::Null => "null",
            Self::List(_) => "array",
            Self::Map(_) | Self::KeyedMap(_) => "map",
            Self::Struct(_) => "struct",
            Self::Decimal { .. } => "decimal",
            Self::Enum(_) => "enum",
            Self::StructuralUnion { .. } => "structural union",
            Self::TaggedUnion { .. } => "tagged union",
            Self::Payload(_) => "unmaterialized payload",
        }
    }

    /// Converts an evaluator result into the materialized value algebra.
    ///
    /// # Errors
    /// An unresolved payload witness is evaluator state and cannot cross the
    /// materialization boundary.
    pub fn into_value(self) -> Result<Value, Error> {
        Ok(match self {
            Self::Bool(value) => Value::Bool(value),
            Self::Int(value) => Value::Int(value),
            Self::Uint(value) => Value::Uint(value),
            Self::Double(value) => Value::Double(value),
            Self::String(value) => Value::String(value),
            Self::Bytes(value) => Value::Bytes(value),
            Self::Duration(value) => Value::Duration(value),
            Self::Timestamp(value) => Value::Timestamp(value),
            Self::Date(value) => Value::Date(value),
            Self::Time(value) => Value::Time(value),
            Self::TimestampNtz(value) => Value::TimestampNtz(value),
            Self::Interval {
                months,
                days,
                nanoseconds,
            } => Value::Interval {
                months,
                days,
                nanoseconds,
            },
            Self::Uuid(value) => Value::Uuid(value),
            Self::Null => Value::Null,
            Self::List(items) => Value::Array(
                items
                    .into_iter()
                    .map(Self::into_value)
                    .collect::<Result<_, _>>()?,
            ),
            Self::Map(entries) => {
                let mut mapped = BTreeMap::new();
                for (key, value) in entries {
                    mapped.insert(key, value.into_value()?);
                }
                Value::Map(mapped)
            }
            Self::KeyedMap(entries) => Value::KeyedMap(
                entries
                    .into_iter()
                    .map(|(key, value)| Ok((key.into_value()?, value.into_value()?)))
                    .collect::<Result<_, Error>>()?,
            ),
            Self::Struct(fields) => Value::Struct(
                fields
                    .into_iter()
                    .map(|(name, value)| Ok((name, value.into_value()?)))
                    .collect::<Result<_, Error>>()?,
            ),
            Self::Decimal { unscaled, scale } => Value::Decimal { unscaled, scale },
            Self::Enum(symbol) => Value::Enum(symbol),
            Self::StructuralUnion { branch, value } => Value::StructuralUnion {
                branch,
                value: Box::new(value.into_value()?),
            },
            Self::TaggedUnion { case, payload } => {
                Value::TaggedUnion(Box::new(crate::value::TaggedUnionValue {
                    case,
                    payload: payload
                        .into_iter()
                        .map(|(name, value)| Ok((name, value.into_value()?)))
                        .collect::<Result<_, Error>>()?,
                }))
            }
            Self::Payload(_) => {
                return Err(fault(String::from(
                    "an unresolved payload cannot leave expression evaluation",
                )));
            }
        })
    }
}

/// Sorted-field struct comparison, shared by structural equality and
/// the expression `==` operator: stable-sort both sides by name, compare
/// positionally. For well-formed structs (unique names, enforced at
/// construction) this IS by-name equality and agrees with the canonical
/// bytes; for malformed values it stays reflexive, symmetric, and
/// transitive, which `Eq` promises unconditionally.
fn struct_fields_eq(
    a: &[(String, EvalValue)],
    b: &[(String, EvalValue)],
    values: impl Fn(&str, &EvalValue, &EvalValue) -> bool,
) -> bool {
    if a.len() != b.len() {
        return false;
    }
    fn sorted(fields: &[(String, EvalValue)]) -> alloc::vec::Vec<&(String, EvalValue)> {
        let mut refs: alloc::vec::Vec<&(String, EvalValue)> = fields.iter().collect();
        crate::sort::by(&mut refs, |x, y| x.0.cmp(&y.0));
        refs
    }
    sorted(a)
        .into_iter()
        .zip(sorted(b))
        .all(|(x, y)| x.0 == y.0 && values(&x.0, &x.1, &y.1))
}

fn keyed_map_eq(a: &[(EvalValue, EvalValue)], b: &[(EvalValue, EvalValue)]) -> bool {
    keyed_map_eq_by(a, b, EvalValue::eq)
}

fn keyed_map_eq_by(
    a: &[(EvalValue, EvalValue)],
    b: &[(EvalValue, EvalValue)],
    values: impl Fn(&EvalValue, &EvalValue) -> bool + Copy,
) -> bool {
    if a.len() != b.len() {
        return false;
    }
    fn canonical(entries: &[(EvalValue, EvalValue)]) -> Option<BTreeMap<Vec<u8>, &EvalValue>> {
        let mut keyed = BTreeMap::new();
        for (key, value) in entries {
            let key = key.clone().into_value().ok()?;
            if keyed
                .insert(crate::value::canonical_value_bytes(&key), value)
                .is_some()
            {
                return None;
            }
        }
        Some(keyed)
    }
    if let (Some(a), Some(b)) = (canonical(a), canonical(b)) {
        return a
            .into_iter()
            .zip(b)
            .all(|((a_key, a_value), (b_key, b_value))| {
                a_key == b_key && values(a_value, b_value)
            });
    }

    // `Payload` is the only evaluator witness without a core value and cannot
    // inhabit a materialized map key. Keep `Eq` total even for that transient,
    // malformed state instead of assigning it a fake canonical byte string.
    let mut matched = alloc::vec![false; b.len()];
    a.iter().all(|(a_key, a_value)| {
        let found = b.iter().enumerate().position(|(index, (b_key, b_value))| {
            !matched[index] && a_key == b_key && values(a_value, b_value)
        });
        if let Some(index) = found {
            matched[index] = true;
            true
        } else {
            false
        }
    })
}

/// Names and types visible to an expression. Keys may be dotted
/// (`data.text`) for pre-resolved leaves, or bare roots. The
/// A handler signature may offer the reserved `now` binding. The expression
/// parser accepts it only through the function spelling `now()`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Signature {
    // The sealed application grid provides cast proofs even in an older
    // source context that exposed the whole metadata projection as variant.
    app_leaf_types: Option<Arc<BTreeMap<String, DataType>>>,
    input_casts: Option<Arc<Vec<DataType>>>,
    // Diagnostic recovery may retain a failed initializer's type so later
    // reads do not invent a second error. It can never return a runnable tree.
    diagnostic_recovery: bool,
    names: BTreeMap<String, DataType>,
    // Only the source checker supplies reduced lexical values. Independent
    // plan validation needs the types, not a copy of the host's environment.
    constants: Option<Arc<BTreeMap<String, EvalValue>>>,
    types: BTreeMap<String, NarrowType>,
    /// Positive path tests retain their conversion as well as their result
    /// type. `names` keeps the operand type for independent validation.
    narrowed: BTreeMap<String, Box<NarrowTarget>>,
    /// A closed match restricts the cases without converting the value to
    /// its payload. The declared type remains available after a state write.
    selected_cases: BTreeMap<String, DataType>,
    /// Exact roots whose descendants belong to Rastok's statically sealed
    /// metadata grid. `meta` itself is implicit; join aliases such as
    /// `left.meta` are declared here so `variant` cannot become a general
    /// member-access escape hatch.
    metadata_roots: BTreeSet<String>,
}

impl Signature {
    /// Allow one explicit cast of the whole invocation input. The source
    /// checker must discharge this obligation against every incoming route.
    pub fn require_input_cast(&mut self, ty: &DataType) -> bool {
        let types = Arc::make_mut(self.input_casts.get_or_insert_with(Arc::default));
        if types.contains(ty) {
            return false;
        }
        types.push(ty.clone());
        true
    }
    /// Adds the graph's inferred application metadata types for optional
    /// selections and proofs. Nothing is inferred from a read.
    #[must_use]
    pub fn with_app_leaf_types(mut self, types: Arc<BTreeMap<String, DataType>>) -> Self {
        self.app_leaf_types = Some(types);
        self
    }
    /// Starts an empty signature.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares a visible name, dotted or bare.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, ty: DataType) -> Self {
        let name = name.into();
        if let Some(constants) = &mut self.constants
            && constants.contains_key(&name)
        {
            Arc::make_mut(constants).remove(&name);
        }
        self.narrowed.remove(&name);
        self.selected_cases.remove(&name);
        self.names.insert(name, ty);
        self
    }

    /// Declares an immutable value already reduced by the source checker.
    /// Its spelling in the expression tree is not substituted here.
    #[must_use]
    pub fn with_constant(self, name: String, ty: DataType, value: &Value) -> Self {
        let mut signature = self.with(name.clone(), ty);
        Arc::make_mut(signature.constants.get_or_insert_with(Arc::default))
            .insert(name, EvalValue::from(value.clone()));
        signature
    }

    /// Declares one exact metadata projection root. Its leaves are verified
    /// by the host compiler against the sealed sys/app/ext schema after the
    /// full unit has been checked.
    #[must_use]
    pub fn with_metadata(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.names.insert(name.clone(), DataType::Variant);
        self.metadata_roots.insert(name);
        self
    }

    /// Whether an exact dotted binding is a metadata projection root.
    #[must_use]
    pub fn is_metadata_root(&self, name: &str) -> bool {
        name == "meta" || self.metadata_roots.contains(name)
    }

    /// The type of an exact name, if declared.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&DataType> {
        self.narrowed
            .get(name)
            .map(|target| match target.as_ref() {
                NarrowTarget::Type(target) => target.ty(),
                NarrowTarget::Case { payload, .. } => payload.as_ref(),
            })
            .or_else(|| self.selected_cases.get(name))
            .or_else(|| self.names.get(name))
    }

    /// Enter a lexical child. Immutable names remain visible; the parent's
    /// contextual key is never the child's key.
    pub fn without_instance_key(mut self) -> Self {
        self.names.remove("instance.key");
        self
    }

    /// Records the closed type selected by a match arm. Unlike a positive
    /// `is`, selection keeps the tagged value rather than extracting its
    /// payload, and does not replace the path's declared type.
    #[must_use]
    pub fn with_selected_cases(mut self, scrutinee: &Expr, ty: DataType) -> Self {
        let path = match scrutinee {
            Expr::Path(path) => path,
            // A prior positive fact can have materialized a path read as
            // `As`. Keep that conversion and select the same source path;
            // an arbitrary computed scrutinee supplies no such fact.
            Expr::As { expr, target } => match expr.as_ref() {
                Expr::Path(path) if self.narrowed.get(&path.join(".")) == Some(target) => path,
                _ => return self,
            },
            _ => return self,
        };
        self.selected_cases.insert(path.join("."), ty);
        self
    }

    /// Returns the signature that holds when `predicate` evaluated to true.
    ///
    /// The operation is deliberately syntactic and conservative: a positive
    /// `is` test narrows its path, and both sides of `&&` hold on the true
    /// branch. Negation, disjunction and arbitrary boolean equivalence do not
    /// manufacture facts.
    #[must_use]
    pub fn narrowed_by(&self, predicate: &Expr) -> Self {
        let mut narrowed = self.clone();
        narrowed.apply_true_facts(predicate);
        narrowed
    }

    /// Ends type facts about a state cell and its members after an
    /// assignment. The right-hand side still uses the pre-write facts;
    /// subsequent statements read the declared types kept in `names`.
    pub fn invalidate_narrowing(&mut self, root: &str) {
        let unaffected = |path: &str| {
            path != root
                && !path
                    .strip_prefix(root)
                    .is_some_and(|suffix| suffix.starts_with('.'))
        };
        self.narrowed.retain(|path, _| unaffected(path));
        self.selected_cases.retain(|path, _| unaffected(path));
    }

    fn apply_true_facts(&mut self, predicate: &Expr) {
        match predicate {
            Expr::Is { expr, target } => {
                if let Expr::Path(segments) = expr.as_ref() {
                    let path = segments.join(".");
                    if matches!(target.as_ref(), NarrowTarget::Type(ty)
                        if self.get(&path) == Some(ty.ty()))
                    {
                        return;
                    }
                    self.narrowed.insert(path, target.clone());
                }
            }
            Expr::Binary {
                op: BinaryOp::And,
                left,
                right,
                ..
            } => {
                self.apply_true_facts(left);
                self.apply_true_facts(right);
            }
            _ => {}
        }
    }

    /// Declares one named narrowing target. Alias spelling is compile-time
    /// only; expression trees carry the resolved logical type.
    #[must_use]
    pub fn with_type(mut self, name: impl Into<String>, ty: DataType) -> Self {
        self.types.insert(name.into(), NarrowType::new(ty));
        self
    }

    /// Declares a tagged-union target whose untagged variant projection uses
    /// a boundary-supplied discriminator.
    pub fn with_discriminated_type(
        mut self,
        name: impl Into<String>,
        ty: DataType,
        discriminator: Discriminator,
    ) -> Result<Self, NarrowTypeError> {
        self.types
            .insert(name.into(), NarrowType::discriminated(ty, discriminator)?);
        Ok(self)
    }

    fn type_named(&self, name: &str) -> Option<NarrowType> {
        self.types
            .get(name)
            .cloned()
            .or_else(|| builtin_type(name).map(NarrowType::new))
    }
}

/// One resolved type target carried by `is` or `as`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrowType {
    ty: DataType,
    discriminator: Option<Discriminator>,
    source: Option<Box<DataType>>,
}

impl NarrowType {
    /// A target requiring no external discriminator.
    #[must_use]
    pub fn new(ty: DataType) -> Self {
        Self {
            ty,
            discriminator: None,
            source: None,
        }
    }

    /// A checked representation change. The reader verifies the source type
    /// against the operand; the carrier alone does not encode its float width.
    #[must_use]
    pub fn conversion(source: DataType, target: DataType) -> Self {
        Self {
            ty: target,
            discriminator: None,
            source: Some(Box::new(source)),
        }
    }

    /// The independently checkable source of a representation change.
    #[must_use]
    pub fn source(&self) -> Option<&DataType> {
        self.source.as_deref()
    }

    /// A target with its resolved boundary discriminator.
    pub fn discriminated(
        ty: DataType,
        discriminator: Discriminator,
    ) -> Result<Self, NarrowTypeError> {
        let DataType::TaggedUnion(union) = &ty else {
            return Err(NarrowTypeError::DiscriminatorOnNonTaggedType(ty));
        };
        if let Some(case) = discriminator.mapping().values().find(|case| {
            !union
                .cases()
                .iter()
                .any(|candidate| candidate.name() == case.as_str())
        }) {
            return Err(NarrowTypeError::UnknownMappedCase(case.clone()));
        }
        Ok(Self {
            ty,
            discriminator: Some(discriminator),
            source: None,
        })
    }

    /// Logical target.
    #[must_use]
    pub const fn ty(&self) -> &DataType {
        &self.ty
    }

    /// Optional external-to-tagged projection rule.
    #[must_use]
    pub const fn discriminator(&self) -> Option<&Discriminator> {
        self.discriminator.as_ref()
    }
}

/// Invalid declaration of a named expression narrowing target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NarrowTypeError {
    /// Only a tagged union can consume an external discriminator.
    DiscriminatorOnNonTaggedType(DataType),
    /// A static external mapping names no case in the target union.
    UnknownMappedCase(String),
}

impl fmt::Display for NarrowTypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DiscriminatorOnNonTaggedType(ty) => {
                write!(f, "a discriminator cannot be attached to {ty}")
            }
            Self::UnknownMappedCase(case) => {
                write!(f, "a discriminator mapping names undeclared case `{case}`")
            }
        }
    }
}

impl core::error::Error for NarrowTypeError {}

/// Resolved target of a narrowing operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NarrowTarget {
    /// A logical type, possibly with a boundary discriminator.
    Type(Box<NarrowType>),
    /// One named case of the operand's tagged-union type.
    Case {
        /// Semantic discriminant.
        name: String,
        /// Resolved closed struct payload exposed after a successful test.
        payload: Box<DataType>,
    },
}

fn builtin_type(name: &str) -> Option<DataType> {
    Some(match name {
        "null" => DataType::Null,
        "bool" => DataType::Bool,
        "sbyte" => DataType::SBYTE,
        "byte" => DataType::BYTE,
        "short" => DataType::SHORT,
        "ushort" => DataType::USHORT,
        "int" => DataType::INT,
        "uint" => DataType::UINT,
        "long" => DataType::LONG,
        "ulong" => DataType::ULONG,
        "half" => DataType::HALF,
        "float" => DataType::FLOAT,
        "double" => DataType::DOUBLE,
        "decimal" => DataType::Number,
        "string" => DataType::String,
        "duration" => DataType::DURATION,
        "timestamp" => DataType::TIMESTAMP,
        "variant" => DataType::Variant,
        _ => return None,
    })
}

/// Bridge exposing Rastok state to the expression evaluator. Lookup mirrors compilation:
/// the full dotted path is offered first, then the bare root.
pub trait Bindings {
    /// The value bound to `name`, if any.
    ///
    /// # Errors
    /// A binding that is evaluated on demand can refuse its value, for
    /// example when civil `now()` exceeds the timestamp carrier.
    fn get(&self, name: &str) -> Result<Option<EvalValue>, Error>;

    /// The whole payload behind a [`EvalValue::Payload`] witness,
    /// materialized. The default has no payload provenance: a witness
    /// reaching an environment that cannot honor it is a fault, not
    /// a silent value.
    ///
    /// # Errors
    /// When this environment carries no payload.
    fn payload(&self, reference: &PayloadSource) -> Result<EvalValue, Error> {
        Err(fault(format!(
            "payload {reference:?} is not available in this environment"
        )))
    }

    /// The bytes behind an [`Expr::Asset`] reference. The default
    /// has no asset table.
    ///
    /// # Errors
    /// When this environment carries no assets.
    fn asset(&self, index: u32) -> Result<EvalValue, Error> {
        Err(fault(format!("asset {index} is not available here")))
    }
}

impl Bindings for BTreeMap<String, EvalValue> {
    fn get(&self, name: &str) -> Result<Option<EvalValue>, Error> {
        Ok(BTreeMap::get(self, name).cloned())
    }
}

/// What a compiler diagnostic is about, machine-readably. Messages
/// are never stable; kinds are — callers key on them, never on text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// Any fault without a dedicated kind yet.
    General,
    /// A literal does not fit its declared integer destination.
    IntegerRange(IntegerType),
    /// A written numeric literal loses information in its destination.
    NumericLiteral(Box<DataType>),
    /// A string literal exceeds the character limit of its destination.
    StringTooLong(u32),
    /// A numeric member cannot be assigned to its declared destination.
    NumericMember(Box<(DataType, DataType)>),
    /// A plain cast of `data` would require a proof from the incoming routes.
    InputCast(Box<DataType>),
    /// A read of the owner-local key before its type is available.
    MissingInstanceKey,
    /// A static map literal carrying the same key twice.
    DuplicateMapKey,
    /// A malformed build-time `asset(…)` call. The source compiler adapts
    /// this to the asset diagnostic family rather than a generic expression
    /// fault.
    AssetCall,
    /// An expression nesting beyond [`MAX_EXPRESSION_DEPTH`], refused by
    /// the parse-time depth check before any recursive pass uses the call
    /// stack. Carries the measured depth: the STRUCTURED payload the
    /// registered diagnostic emits, never the human sentence.
    TooDeep {
        /// The nesting depth reached when the check refused.
        depth: usize,
    },
}

/// Native expression compiler diagnostic; the caller adapts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The stable machine-readable discriminant.
    pub kind: DiagnosticKind,
    /// What is wrong.
    pub message: String,
    /// Byte range inside the compiled expression text.
    pub range: Range<usize>,
}

/// Expression evaluation error — value errors only; static type errors are
/// rejected at compilation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// Stable failure family.
    pub kind: ErrorKind,
    /// What failed.
    pub message: String,
}

/// Stable expression failure family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    /// Ordinary evaluation failure.
    Evaluation,
    /// The requested civil time or temporal difference exceeds its carrier.
    TimeOutOfRange,
    /// Checked `as`/`is` narrowing failure that is not a simple mismatch.
    Narrowing(NarrowingFailure),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl core::error::Error for Error {}

/// Canonical typed expression tree — one form for hashing, planning, and
/// evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    /// The expression.
    pub root: Expr,
    /// The expression's static type.
    pub ty: DataType,
}

/// One expression node.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// A literal value.
    Literal(Value),
    /// A build-time asset by table index (D-2026-08-10-5): evaluates
    /// to the blob's bytes through [`Bindings::asset`]; the HASH
    /// seals the content digest, never the index or the path.
    Asset(u32),
    /// A dotted access path, resolved through bindings at evaluation.
    Path(Vec<String>),
    /// Unary operation.
    Unary {
        /// The operator.
        op: UnaryOp,
        /// The operand.
        expr: Box<Expr>,
    },
    /// Binary operation.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// Operand schemas for numeric equality or width-sensitive arithmetic.
        /// The package reader re-derives them from both operands.
        number_types: Option<Box<(DataType, DataType)>>,
        /// Left operand.
        left: Box<Expr>,
        /// Right operand.
        right: Box<Expr>,
    },
    /// `cond ? then : otherwise`
    Ternary {
        /// The condition.
        cond: Box<Expr>,
        /// Expression selected when true.
        then: Box<Expr>,
        /// Expression selected when false.
        otherwise: Box<Expr>,
    },
    /// Index access `base[index]`.
    Index {
        /// The indexed collection.
        base: Box<Expr>,
        /// The index or key.
        index: Box<Expr>,
    },
    /// Registered function call.
    Call {
        /// The function.
        function: Function,
        /// The arguments.
        args: Vec<Expr>,
    },
    /// List literal.
    List(Vec<Expr>),
    /// Map literal with string keys.
    MapLit(Vec<(String, Expr)>),
    /// A closed struct constructed by the host value grammar. Fields are
    /// canonicalized by UTF-8 name before this node enters HIR.
    Struct(Vec<(String, Expr)>),
    /// A named case of one resolved tagged union. Carrying the union here
    /// makes a forged tree independently checkable; evaluation uses only the
    /// case and payload after validation.
    Tagged {
        /// The exact resolved union whose case is constructed.
        union: Box<TaggedUnionType>,
        /// Semantic case name.
        case: String,
        /// Closed payload fields in canonical name order.
        fields: Vec<(String, Expr)>,
    },
    /// Checked type or tagged-case predicate.
    Is {
        /// Tested expression.
        expr: Box<Expr>,
        /// Resolved target.
        target: Box<NarrowTarget>,
    },
    /// Checked conversion to a type or tagged-case payload.
    As {
        /// Converted expression.
        expr: Box<Expr>,
        /// Resolved target.
        target: Box<NarrowTarget>,
    },
    /// A checked conversion that returns null on a type or case mismatch.
    TryAs {
        /// Converted expression, evaluated once.
        expr: Box<Expr>,
        /// Resolved target.
        target: Box<NarrowTarget>,
    },
}

/// Unary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    /// Logical negation.
    Not,
    /// Arithmetic negation.
    Neg,
}

impl fmt::Display for UnaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Not => "!",
            Self::Neg => "-",
        })
    }
}

/// Binary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `%`
    Rem,
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `in`: array elements or map keys.
    In,
    /// `&&`, short-circuit.
    And,
    /// `||`, short-circuit.
    Or,
}

impl fmt::Display for BinaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::In => "in",
            Self::And => "&&",
            Self::Or => "||",
        })
    }
}

/// The registered function vocabulary of the subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    /// `asset("path", content_type?)` — compiler-bound build-time bytes.
    /// The expression parser recognizes the ordinary call; the source compiler
    /// must replace it with [`Expr::Asset`] before a plan can validate.
    Asset,
    /// `duration("2h30m")` — CEL/Go format; no `min`, `d`, or `w`.
    Duration,
    /// `timestamp("2026-01-05T00:00:00Z")` — RFC 3339, UTC only.
    Timestamp,
    /// `size(string | bytes | list | map)`
    Size,
    /// `decimal("1.50")` — Rastok's exact-number constructor: a
    /// standard JSON number at its WRITTEN scale (D-2026-08-13-1);
    /// the integer fold applies to the written scale.
    Decimal,
    /// Final-member presence. The parser lowers `has(object.member)` to
    /// `[object, literal-member-name]`, never a potentially failing read.
    Has,
    /// `string(x)`: canonical scalar rendering, never an implicit cast.
    String,
    /// Field selection on a computed receiver. The second operand is a
    /// literal member name; this has no standalone source function.
    Member,
    /// `s.contains(t)`, a scalar-sequence substring.
    Contains,
    /// `s.startsWith(t)`, a scalar-sequence prefix.
    StartsWith,
    /// `s.endsWith(t)`, a scalar-sequence suffix.
    EndsWith,
    /// `base.?field`; the second operand is a static field name.
    OptionalMember,
    /// `base[?index]` on an array or map.
    OptionalIndex,
    /// A lazy default for a nullable operand.
    OrValue,
}

impl Function {
    fn materializes_nullable_result(&self) -> bool {
        matches!(
            self,
            Self::OptionalMember
                | Self::OptionalIndex
                | Self::OrValue
                | Self::Duration
                | Self::Timestamp
                | Self::Decimal
        )
    }
}

impl fmt::Display for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Asset => "asset",
            Self::Duration => "duration",
            Self::Timestamp => "timestamp",
            Self::Size => "size",
            Self::Decimal => "decimal",
            Self::Has => "has",
            Self::String => "string",
            Self::Member => ".",
            Self::Contains => "contains",
            Self::StartsWith => "startsWith",
            Self::EndsWith => "endsWith",
            Self::OptionalMember => ".?",
            Self::OptionalIndex => "[?]",
            Self::OrValue => "orValue",
        })
    }
}

/// Compiles expression text against a signature into a typed tree.
///
/// # Errors
///
/// Returns every diagnostic found; an erroneous expression never
/// produces a tree.
pub fn compile(text: &str, signature: &Signature) -> Result<Tree, Vec<Diagnostic>> {
    compile_contextual(text, signature, None)
}

/// Compiles an expression in a position with a declared expected type.
/// Enum symbols are values only in this context or opposite an enum operand
/// of `==` / `!=`; they never become visible bindings.
/// Empty collection constructors use the declared element types.
///
/// # Errors
/// Returns expression diagnostics, including ambiguous enum symbols.
pub fn compile_with_expected_type(
    text: &str,
    signature: &Signature,
    expected: &DataType,
) -> Result<Tree, Vec<Diagnostic>> {
    compile_contextual(text, signature, Some(expected))
}

/// Recovers only the static type of a refused initializer to diagnose the
/// following statements. No expression or executable plan escapes this path.
#[must_use]
pub fn diagnostic_result_type(
    text: &str,
    signature: &Signature,
    expected: Option<&DataType>,
) -> Option<DataType> {
    let mut signature = signature.clone();
    signature.diagnostic_recovery = true;
    compile_contextual(text, &signature, expected)
        .ok()
        .map(|t| t.ty)
}

fn compile_contextual(
    text: &str,
    signature: &Signature,
    expected: Option<&DataType>,
) -> Result<Tree, Vec<Diagnostic>> {
    let mut tokens = lex(text)?;
    if let Some(expected) = expected {
        contextual_integer_tokens(&mut tokens, text, expected).map_err(|error| vec![error])?;
    }
    let mut memberships = Vec::new();
    let mut parser = ExprParser {
        tokens: &tokens,
        pos: 0,
        text,
        signature,
        memberships: &mut memberships,
        depth: 0,
    };
    let mut root = parser.ternary().map_err(|diagnostic| vec![diagnostic])?;
    // The depth gate, FIRST — before the trailing-input check drops
    // the tree and before the type-checker, the hasher, or the
    // lowering recurse over it on the machine stack. The parser's own
    // recursion is guarded above, but a left-fold chain (`1 + 1 + …`)
    // builds depth with no parser recursion at all; it is caught
    // here, iteratively. This expression bound is independent of serialized
    // containment. The refused tree is dismantled iteratively, never dropped
    // through a recursive `Drop`.
    let depth = structural_depth(&root);
    if depth > MAX_EXPRESSION_DEPTH {
        let range = 0..text.len();
        dismantle(root);
        return Err(vec![Diagnostic {
            kind: DiagnosticKind::TooDeep { depth },
            message: String::from("the expression nests deeper than the expression budget"),
            range,
        }]);
    }
    if let Some(token) = parser.tokens.get(parser.pos) {
        return Err(vec![Diagnostic {
            kind: DiagnosticKind::General,
            message: parser
                .case_comparison_hint(&root)
                .unwrap_or_else(|| String::from("unexpected trailing input")),
            range: token.range.clone(),
        }]);
    }
    resolve_contextual_literals(&mut root, signature, expected, text)
        .map_err(|diagnostic| vec![diagnostic])?;
    if let Some(expected) = expected {
        resolve_declared_members(&mut root, expected, signature, text)
            .map_err(|diagnostic| vec![diagnostic])?;
    }
    let source = MembershipSource {
        text,
        ranges: &memberships,
    };
    let ty = check_node(&root, signature, CheckPass::Located(&source))
        .map_err(|diagnostic| vec![diagnostic])?;
    resolve_narrowed_reads(&mut root, signature);
    // Resolved conversions also spend the transported expression budget.
    let mut constructors = Vec::new();
    let depth = measure_depth(&root, |node| {
        if let Expr::Call { function, args } = node
            && matches!(
                function,
                Function::Duration | Function::Timestamp | Function::Decimal
            )
            && let [arg] = args.as_slice()
        {
            constructors.push((function, args.as_slice(), arg));
        }
    });
    if depth > MAX_EXPRESSION_DEPTH {
        dismantle(root);
        return Err(vec![Diagnostic {
            kind: DiagnosticKind::TooDeep { depth },
            message: String::from(
                "the resolved expression exceeds the expression depth budget; compiler-added conversions count",
            ),
            range: 0..text.len(),
        }]);
    }
    // Inspect constants only after resolving conversions (notably float
    // width in string(x)) and bounding the tree before evaluation.
    if !signature.diagnostic_recovery {
        for (function, args, arg) in constructors {
            if let Some(constant) = plan_constant(arg, signature) {
                constant
                    .and_then(|value| apply_function(function, args, &[value]))
                    .map_err(|err| {
                        vec![Diagnostic {
                            kind: DiagnosticKind::General,
                            message: err.message,
                            range: 0..text.len(),
                        }]
                    })?;
            }
        }
    }
    Ok(Tree { root, ty })
}

/// Propagate a declaration through constructors and alternatives, never through
/// a read of an already-constructed collection.
fn resolve_declared_members(
    root: &mut Expr,
    expected: &DataType,
    signature: &Signature,
    text: &str,
) -> Result<(), Diagnostic> {
    let too_long = |max| Diagnostic {
        kind: DiagnosticKind::StringTooLong(max),
        message: format!("the string exceeds {max} characters"),
        range: 0..text.len(),
    };
    if bind_string_literal(root, expected).map_err(too_long)? {
        return Ok(());
    }
    if let DataType::StructuralUnion(union) = expected {
        let mut matching = union
            .branches()
            .iter()
            .filter(|branch| match (&*root, branch) {
                (Expr::List(items), DataType::Array(array)) => array
                    .length()
                    .is_none_or(|n| n.get() as usize == items.len()),
                (Expr::MapLit(_), DataType::Map(_)) => true,
                _ => false,
            });
        if let Some(branch) = matching.next()
            && matching.next().is_none()
        {
            return resolve_declared_members(root, branch, signature, text);
        }
    }
    let resolve_element = |item: &mut Expr, expected: &DataType| -> Result<DataType, Diagnostic> {
        resolve_declared_members(item, expected, signature, text)?;
        let ty = check(item, signature, Some(text))?;
        if ty != *expected
            && matches!(expected, DataType::StructuralUnion(_))
            && !matches!(ty, DataType::StructuralUnion(_))
            && ty.is_assignable_to(expected)
        {
            *item = Expr::As {
                expr: Box::new(item.clone()),
                target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(
                    expected.clone(),
                )))),
            };
            Ok(expected.clone())
        } else {
            Ok(ty)
        }
    };
    let needs_type = match (&mut *root, expected) {
        (Expr::List(items), DataType::Array(array)) => {
            let mut fits = array
                .length()
                .is_none_or(|n| n.get() as usize == items.len());
            let mut members = Vec::with_capacity(items.len());
            for item in items {
                let ty = resolve_element(item, array.element())?;
                fits &= ty.is_assignable_to(array.element());
                members.push((item, ty));
            }
            let inferred = declared_numeric_members(members, array.element(), text)?;
            fits && !DataType::array(inferred).is_assignable_to(expected)
        }
        (Expr::MapLit(entries), DataType::Map(map)) => {
            let mut fits = entries.is_empty() || map.key() == &DataType::String;
            let mut members = Vec::with_capacity(entries.len());
            for (_, value) in entries {
                let ty = resolve_element(value, map.value())?;
                fits &= ty.is_assignable_to(map.value());
                members.push((value, ty));
            }
            let inferred = declared_numeric_members(members, map.value(), text)?;
            if let Some(ty) = bind_bounded_map_keys(root, &inferred, map).map_err(too_long)? {
                if ty.is_assignable_to(expected) && ty.changes_carrier_to(expected) {
                    assign_member(root, &ty, expected);
                }
                return Ok(());
            }
            fits && !DataType::string_map(inferred).is_assignable_to(expected)
        }
        (
            Expr::Ternary {
                cond,
                then,
                otherwise,
            },
            _,
        ) => {
            let narrowed = signature.narrowed_by(cond);
            let string_arm = matches!(then.as_ref(), Expr::Literal(Value::String(_)))
                || matches!(otherwise.as_ref(), Expr::Literal(Value::String(_)));
            let optional_collection = matches!(
                (then.as_ref(), otherwise.as_ref()),
                (Expr::List(_) | Expr::MapLit(_), Expr::Literal(Value::Null))
                    | (Expr::Literal(Value::Null), Expr::List(_) | Expr::MapLit(_))
            ) && matches!(
                without_optional_null(expected),
                DataType::Array(_) | DataType::Map(_) | DataType::Bytes(_)
            ) && matches!(expected, DataType::StructuralUnion(_));
            resolve_declared_members(then, expected, &narrowed, text)?;
            resolve_declared_members(otherwise, expected, signature, text)?;
            let numeric = without_optional_null(expected);
            if numeric.is_numeric() {
                let a = check(then, &narrowed, Some(text))?;
                let b = check(otherwise, signature, Some(text))?;
                declared_numeric_members(
                    [(then.as_mut(), a), (otherwise.as_mut(), b)],
                    numeric,
                    text,
                )?;
            } else if optional_collection {
                let a = check(then, &narrowed, Some(text))?;
                let b = check(otherwise, signature, Some(text))?;
                if a.is_assignable_to(expected) && b.is_assignable_to(expected) {
                    assign_member(then, &a, expected);
                    assign_member(otherwise, &b, expected);
                }
            } else if string_arm
                && matches!(expected, DataType::StructuralUnion(_))
                && bounded_string_branch(expected).is_some()
            {
                // A bounded literal already carries the union. Its other arm,
                // such as null, must carry its own branch of that same union.
                let a = check(then, &narrowed, Some(text))?;
                let b = check(otherwise, signature, Some(text))?;
                if &a == expected && b.is_assignable_to(expected) {
                    assign_member(otherwise, &b, expected);
                } else if &b == expected && a.is_assignable_to(expected) {
                    assign_member(then, &a, expected);
                }
            }
            false
        }
        (
            Expr::Call {
                function: Function::OrValue,
                args,
            },
            _,
        ) if without_optional_null(expected).is_numeric() => {
            let expected = without_optional_null(expected);
            if let [base, default] = args.as_mut_slice() {
                let source = check(base, signature, Some(text))?;
                if let Some(present) = present_type(&source)
                    && present.is_numeric()
                {
                    resolve_declared_members(default, expected, signature, text)?;
                    let fallback = check(default, signature, Some(text))?;
                    if fallback.is_numeric() {
                        if !present.is_assignable_to(expected) {
                            return Err(member_refusal(base, 0, &present, expected, text));
                        }
                        if !fallback.is_assignable_to(expected) {
                            let mut err = member_refusal(default, 1, &fallback, expected, text);
                            if &present == expected {
                                // This is a refusal of the fallback by the receiver itself.
                                err.kind = DiagnosticKind::General;
                            }
                            return Err(err);
                        }
                        let common = join_types(&present, &fallback);
                        if needs_declared_join(&common, [&present, &fallback], expected) {
                            let optional =
                                nullable_result(expected.clone()).map_err(|message| {
                                    Diagnostic {
                                        kind: DiagnosticKind::General,
                                        message,
                                        range: 0..text.len(),
                                    }
                                })?;
                            assign_member(base, &source, &optional);
                            assign_member(default, &fallback, expected);
                        }
                    }
                }
            }
            false
        }
        _ => false,
    };
    if needs_type {
        let value = if matches!(&*root, Expr::MapLit(entries) if entries.is_empty())
            && matches!(expected, DataType::Map(map) if map.key() != &DataType::String)
        {
            Expr::Literal(Value::Map(BTreeMap::new()))
        } else {
            root.clone()
        };
        *root = Expr::As {
            expr: Box::new(value),
            target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(
                expected.clone(),
            )))),
        };
    }
    Ok(())
}

// Union branches are disjoint: at most one can be a bounded string.
fn bounded_string_branch(ty: &DataType) -> Option<&DataType> {
    match ty {
        DataType::BoundedString(_) => Some(ty),
        DataType::StructuralUnion(u) => u
            .branches()
            .iter()
            .find(|b| matches!(b, DataType::BoundedString(_))),
        _ => None,
    }
}

fn has_bounded_string_member(ty: &DataType) -> bool {
    match ty {
        DataType::BoundedString(_) => true,
        DataType::Array(a) => has_bounded_string_member(a.element()),
        DataType::Map(m) => {
            matches!(m.key(), DataType::BoundedString(_)) || has_bounded_string_member(m.value())
        }
        DataType::StructuralUnion(u) => u.branches().iter().any(has_bounded_string_member),
        _ => false,
    }
}

/// Records the proof of a string literal's bound in its declared type.
/// Nonliteral expressions and destinations with no such bound are untouched.
///
/// # Errors
/// Returns the exceeded character limit.
pub fn bind_string_literal(root: &mut Expr, expected: &DataType) -> Result<bool, u32> {
    let Expr::Literal(value @ Value::String(_)) = &*root else {
        return Ok(false);
    };
    let Some(bound @ DataType::BoundedString(max)) = bounded_string_branch(expected) else {
        return Ok(false);
    };
    if !bound.accepts(value) {
        return Err(*max);
    }
    let literal = core::mem::replace(root, Expr::Literal(Value::Null));
    *root = Expr::As {
        expr: Box::new(literal),
        target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(
            expected.clone(),
        )))),
    };
    Ok(true)
}

/// Proves a nonempty literal's key bound without changing its inferred value
/// type. Any conversion of the values is a separate assignment.
///
/// # Errors
/// Returns the limit exceeded by a decoded string key.
pub fn bind_bounded_map_keys(
    root: &mut Expr,
    values: &DataType,
    map: &MapType,
) -> Result<Option<DataType>, u32> {
    let (Expr::MapLit(entries), DataType::BoundedString(max)) = (&*root, map.key()) else {
        return Ok(None);
    };
    if entries.is_empty() {
        return Ok(None);
    }
    if !entries.iter().all(|(key, _)| string_fits(key, *max)) {
        return Err(*max);
    }
    let ty = DataType::Map(map.with_value(values.clone()));
    assign_member(root, &DataType::string_map(values.clone()), &ty);
    Ok(Some(ty))
}

fn member_refusal(
    member: &Expr,
    index: usize,
    source: &DataType,
    target: &DataType,
    text: &str,
) -> Diagnostic {
    let name = match member {
        Expr::Path(path) => format!(" `{}`", path.join(".")),
        _ => format!(" {}", index + 1),
    };
    Diagnostic {
        kind: DiagnosticKind::NumericMember(Box::new((source.clone(), target.clone()))),
        message: format!(
            "member{name} has type {source}; not every {source} fits the declared {target}; use `as?` and handle null"
        ),
        range: 0..text.len(),
    }
}

// A numeric peer is useful only when going through it gives the same value
// as assigning each member directly (including a decimal's scale).
fn needs_declared_join<'a>(
    common: &DataType,
    types: impl IntoIterator<Item = &'a DataType>,
    target: &DataType,
) -> bool {
    !common.is_assignable_to(target)
        || (common != target && types.into_iter().any(|ty| ty.changes_carrier_to(common)))
}

fn assign_member(root: &mut Expr, source: &DataType, target: &DataType) {
    if source != target {
        let operand = core::mem::replace(root, Expr::Literal(Value::Null));
        let ty = if source.changes_carrier_to(target) {
            NarrowType::conversion(source.clone(), target.clone())
        } else {
            NarrowType::new(target.clone())
        };
        *root = Expr::As {
            expr: Box::new(operand),
            target: Box::new(NarrowTarget::Type(Box::new(ty))),
        };
    }
}

fn declared_numeric_members<'a>(
    mut members: impl AsMut<[(&'a mut Expr, DataType)]>,
    expected: &DataType,
    text: &str,
) -> Result<DataType, Diagnostic> {
    let members = members.as_mut();
    if expected.is_numeric() {
        for (i, (item, ty)) in members.iter().enumerate() {
            if ty.is_numeric() && !ty.is_assignable_to(expected) {
                return Err(member_refusal(item, i, ty, expected, text));
            }
        }
        if let Some(ty) = declared_numeric_join(members, expected) {
            return Ok(ty);
        }
    }
    Ok(members
        .iter()
        .map(|(_, ty)| ty.clone())
        .reduce(|a, b| join_types(&a, &b))
        .unwrap_or(DataType::Variant))
}

/// Record direct assignments when joining numeric peers would lose their
/// declared destination or change a carrier on the way there. The source
/// expression and host value constructors produce the same plan nodes.
pub fn declared_numeric_join<T: Borrow<DataType>>(
    members: &mut [(&mut Expr, T)],
    expected: &DataType,
) -> Option<DataType> {
    if !expected.is_numeric() {
        return None;
    }
    if !members
        .iter()
        .all(|(_, ty)| ty.borrow().is_numeric() && ty.borrow().is_assignable_to(expected))
    {
        return None;
    }
    let inferred = members
        .iter()
        .map(|(_, ty)| ty.borrow().clone())
        .reduce(|a, b| join_types(&a, &b))?;
    if needs_declared_join(
        &inferred,
        members.iter().map(|(_, ty)| ty.borrow()),
        expected,
    ) {
        for (root, ty) in members {
            assign_member(root, (*ty).borrow(), expected);
        }
        Some(expected.clone())
    } else {
        Some(inferred)
    }
}

// Resolve enum symbols and receiver-typed defaults before ordinary checking.
// Literal and conversion nodes keep their types through plan validation.
fn resolve_contextual_literals(
    expr: &mut Expr,
    signature: &Signature,
    expected: Option<&DataType>,
    text: &str,
) -> Result<(), Diagnostic> {
    match expr {
        Expr::Path(path) => {
            let enumeration = match expected {
                Some(DataType::Enum(enumeration)) => Some(enumeration),
                Some(DataType::StructuralUnion(union)) => match union.branches() {
                    [DataType::Null, DataType::Enum(enumeration)]
                    | [DataType::Enum(enumeration), DataType::Null] => Some(enumeration),
                    _ => None,
                },
                _ => None,
            };
            if let [symbol] = path.as_slice()
                && let Some(enumeration) = enumeration
                && enumeration.symbols().contains(symbol)
            {
                if signature.get(symbol).is_some() {
                    return Err(Diagnostic {
                        kind: DiagnosticKind::General,
                        message: format!(
                            "`{symbol}` is both a visible binding and a symbol of the expected enum; rename the binding"
                        ),
                        range: 0..text.len(),
                    });
                }
                *expr = Expr::As {
                    expr: Box::new(Expr::Literal(Value::Enum(symbol.clone()))),
                    target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(
                        DataType::Enum(enumeration.clone()),
                    )))),
                };
            }
        }
        Expr::Binary {
            op: BinaryOp::In,
            left,
            right,
            ..
        } => {
            let list_context = matches!(right.as_ref(), Expr::List(_))
                .then(|| check(left, signature, Some(text)).ok().map(DataType::array))
                .flatten();
            resolve_contextual_literals(right, signature, list_context.as_ref(), text)?;
            let container = check(right, signature, Some(text)).ok();
            let member = container.as_ref().and_then(membership_member);
            resolve_contextual_literals(left, signature, member, text)?;
            if let Some(member) = member {
                resolve_declared_members(left, member, signature, text)?;
            }
        }
        Expr::Binary {
            op, left, right, ..
        } => {
            let comparison = matches!(op, BinaryOp::Eq | BinaryOp::Ne);
            let right_type = comparison
                .then(|| check(right, signature, Some(text)).ok())
                .flatten();
            resolve_contextual_literals(left, signature, right_type.as_ref(), text)?;
            let narrowed;
            let right_signature = if *op == BinaryOp::And {
                narrowed = signature.narrowed_by(left);
                &narrowed
            } else {
                signature
            };
            let left_type = comparison
                .then(|| check(left, signature, Some(text)).ok())
                .flatten();
            resolve_contextual_literals(right, right_signature, left_type.as_ref(), text)?;
        }
        Expr::Ternary {
            cond,
            then,
            otherwise,
        } => {
            resolve_contextual_literals(cond, signature, None, text)?;
            resolve_contextual_literals(then, &signature.narrowed_by(cond), expected, text)?;
            resolve_contextual_literals(otherwise, signature, expected, text)?;
        }
        Expr::Unary { expr, .. }
        | Expr::Is { expr, .. }
        | Expr::As { expr, .. }
        | Expr::TryAs { expr, .. } => {
            resolve_contextual_literals(expr, signature, None, text)?;
        }
        Expr::Index { base, index } => {
            resolve_contextual_literals(base, signature, None, text)?;
            resolve_contextual_literals(index, signature, None, text)?;
        }
        Expr::List(items) => {
            let element = match expected {
                Some(DataType::Array(array)) => Some(array.element()),
                Some(DataType::StructuralUnion(union)) => match union.branches() {
                    [DataType::Null, DataType::Array(array)]
                    | [DataType::Array(array), DataType::Null] => Some(array.element()),
                    _ => None,
                },
                _ => None,
            };
            for item in items {
                resolve_contextual_literals(item, signature, element, text)?;
            }
        }
        Expr::Call { function, args } => {
            for arg in &mut *args {
                resolve_contextual_literals(arg, signature, None, text)?;
            }
            // The receiver declares the fallback's type even in an inferred
            // binding. Pass that context into literal containers as well.
            if *function == Function::OrValue
                && let [base, default] = args.as_mut_slice()
                && let Ok(ty) = check(base, signature, Some(text))
                && let Some(present) = present_type(&ty)
                && has_bounded_string_member(&present)
            {
                resolve_declared_members(default, &present, signature, text)?;
            }
        }
        Expr::MapLit(fields) | Expr::Struct(fields) | Expr::Tagged { fields, .. } => {
            for (_, value) in fields {
                resolve_contextual_literals(value, signature, None, text)?;
            }
        }
        Expr::Literal(_) | Expr::Asset(_) => {}
    }
    Ok(())
}

/// Member access already exposes a selected payload's fields. Whole-path
/// reads need the conversion explicitly, including inside collections and
/// local values. No conversion is inferred on a false or fallback branch.
fn resolve_narrowed_reads(expr: &mut Expr, signature: &Signature) {
    let raw_optional = matches!(expr, Expr::TryAs { .. })
        || matches!(expr, Expr::Call { function, .. } if function.materializes_nullable_result());
    let resolved_optional = raw_optional
        .then(|| check(expr, signature, None).ok())
        .flatten()
        .filter(|ty| matches!(ty, DataType::StructuralUnion(_)));
    match expr {
        Expr::Path(segments) => {
            if let Some(target) = signature.narrowed.get(&segments.join(".")) {
                let path = core::mem::replace(expr, Expr::Literal(Value::Null));
                *expr = Expr::As {
                    expr: Box::new(path),
                    target: target.clone(),
                };
            }
        }
        Expr::Unary { expr, .. } => resolve_narrowed_reads(expr, signature),
        Expr::Binary {
            op,
            left,
            right,
            number_types,
        } => {
            let narrowed;
            let right_signature = if *op == BinaryOp::And {
                narrowed = signature.narrowed_by(left);
                &narrowed
            } else {
                signature
            };
            resolve_narrowed_reads(left, signature);
            resolve_narrowed_reads(right, right_signature);
            if !matches!(op, BinaryOp::And | BinaryOp::Or)
                && let (Ok(lhs), Ok(rhs)) = (
                    check(left, signature, None),
                    check(right, right_signature, None),
                )
            {
                let a = without_optional_null(&lhs);
                let b = without_optional_null(&rhs);
                let mut actual = (lhs.clone(), rhs.clone());
                if *op == BinaryOp::In {
                    if let Some(member) = membership_member(&rhs)
                        && lhs.is_assignable_to(member)
                        && lhs.changes_carrier_to(member)
                    {
                        widen_operand(left, &lhs, member);
                    }
                } else if let Some(common) = a.common_numeric_type(b) {
                    for (operand, from, actual) in
                        [(left, &lhs, &mut actual.0), (right, &rhs, &mut actual.1)]
                    {
                        let wanted = if without_optional_null(from) != from {
                            nullable_result(common.clone()).unwrap_or_else(|_| from.clone())
                        } else {
                            common.clone()
                        };
                        if from.changes_carrier_to(&wanted) {
                            widen_operand(operand, from, &wanted);
                            *actual = wanted;
                        }
                    }
                }
                if needs_operand_types(*op, &actual.0, &actual.1) {
                    *number_types = Some(Box::new(actual));
                }
            }
        }
        Expr::Ternary {
            cond,
            then,
            otherwise,
        } => {
            let narrowed = signature.narrowed_by(cond);
            resolve_narrowed_reads(cond, signature);
            resolve_narrowed_reads(then, &narrowed);
            resolve_narrowed_reads(otherwise, signature);
            if let (Ok(a), Ok(b)) = (
                check(then, &narrowed, None),
                check(otherwise, signature, None),
            ) {
                let common = join_types(&a, &b);
                widen_operand(then, &a, &common);
                widen_operand(otherwise, &b, &common);
            }
        }
        Expr::Index { base, index } => {
            resolve_projection_base(base, signature);
            resolve_narrowed_reads(index, signature);
        }
        Expr::Call {
            function:
                Function::Has | Function::Member | Function::OptionalMember | Function::OptionalIndex,
            args,
        } => {
            if let Some((base, rest)) = args.split_first_mut() {
                resolve_projection_base(base, signature);
                for selector in rest {
                    resolve_narrowed_reads(selector, signature);
                }
            }
        }
        Expr::Call {
            function: Function::String,
            args,
        } => {
            if let [arg] = args.as_mut_slice() {
                resolve_narrowed_reads(arg, signature);
                // The outer marker records the rendering width, not a
                // narrowing assertion. Keep any authored cast inside it.
                if let Ok(ty @ (DataType::HALF | DataType::FLOAT)) = check(arg, signature, None) {
                    let inner = core::mem::replace(arg, Expr::Literal(Value::Null));
                    *arg = Expr::As {
                        expr: Box::new(inner),
                        target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(ty)))),
                    };
                }
            }
        }
        Expr::Call {
            function: Function::OrValue,
            args,
        } => {
            if let [base, default] = args.as_mut_slice() {
                resolve_narrowed_reads(base, signature);
                resolve_narrowed_reads(default, signature);
                if let (Ok(a), Ok(b)) = (
                    check(base, signature, None),
                    check(default, signature, None),
                ) && let Some(present) = present_type(&a)
                    && let Some(common) = present.common_numeric_type(&b)
                    && let Ok(optional) = nullable_result(common.clone())
                {
                    widen_operand(base, &a, &optional);
                    widen_operand(default, &b, &common);
                }
            }
        }
        Expr::List(items) => {
            resolve_numeric_elements(items.iter_mut(), signature);
            if !items.is_empty()
                && items
                    .iter()
                    .all(|item| check(item, signature, None) == Ok(DataType::BYTE))
            {
                *expr = byte_array_literal(
                    core::mem::take(items),
                    crate::datatype::BinaryType::Variable,
                );
            }
        }
        Expr::MapLit(fields) => {
            resolve_numeric_elements(fields.iter_mut().map(|(_, v)| v), signature)
        }
        Expr::Call { args, .. } => {
            for arg in args {
                resolve_narrowed_reads(arg, signature);
            }
        }
        Expr::Struct(fields) | Expr::Tagged { fields, .. } => {
            for (_, value) in fields {
                resolve_narrowed_reads(value, signature);
            }
        }
        // A path tested by `is` is not a value emitted under that test.
        Expr::Is { expr, .. } if matches!(expr.as_ref(), Expr::Path(_)) => {}
        Expr::As { expr, target }
            if matches!(expr.as_ref(), Expr::Path(path)
            if signature.narrowed.get(&path.join(".")) == Some(target)) => {}
        Expr::Is { expr, .. } | Expr::As { expr, .. } | Expr::TryAs { expr, .. } => {
            resolve_narrowed_reads(expr, signature)
        }
        Expr::Literal(_) | Expr::Asset(_) => {}
    }
    if let Some(ty) = resolved_optional {
        let operand = core::mem::replace(expr, Expr::Literal(Value::Null));
        *expr = Expr::As {
            expr: Box::new(operand),
            target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(ty)))),
        };
    }
}

fn resolve_projection_base(expr: &mut Expr, signature: &Signature) {
    // Indexing and `has` already inspect the selected structural carrier.
    // A tagged-case test is different: it selects a struct payload, which
    // these operations cannot inspect while it still has its case wrapper.
    if let Expr::Path(path) = expr
        && !matches!(
            signature.narrowed.get(&path.join(".")).map(Box::as_ref),
            Some(NarrowTarget::Case { .. })
        )
    {
        return;
    }
    resolve_narrowed_reads(expr, signature);
}

/// Recognizes the two exact boot-reference forms through the ordinary
/// expression lexer. This is deliberately a root-only recognizer: boot facts
/// are references, not evaluator functions, and cannot be hidden in a
/// calculation.
///
/// # Errors
///
/// A spelling beginning with `env(` or `secret(` must contain exactly one
/// string argument and no surrounding expression. Lexical diagnostics retain
/// their ordinary ranges.
pub fn parse_boot_reference(
    text: &str,
) -> Result<Option<crate::deployment::BootReference>, Vec<Diagnostic>> {
    let tokens = lex(text)?;
    let Some(Spanned {
        tok: Tok::Ident(function @ ("env" | "secret")),
        range,
        ..
    }) = tokens.first()
    else {
        return Ok(None);
    };
    let [
        _,
        Spanned {
            tok: Tok::LParen, ..
        },
        Spanned {
            tok: Tok::Str(argument),
            ..
        },
        Spanned {
            tok: Tok::RParen, ..
        },
    ] = tokens.as_slice()
    else {
        return Err(vec![Diagnostic {
            kind: DiagnosticKind::General,
            message: format!(
                "`{function}()` is a boot reference and takes exactly one string literal"
            ),
            range: range.clone(),
        }]);
    };
    let reference = if *function == "env" {
        crate::deployment::EnvironmentName::new(argument.clone())
            .map(crate::deployment::BootReference::Environment)
    } else {
        crate::deployment::SecretName::new(argument.clone())
            .map(crate::deployment::BootReference::Secret)
    }
    .map_err(|error| {
        vec![Diagnostic {
            kind: DiagnosticKind::General,
            message: error.to_string(),
            range: range.clone(),
        }]
    })?;
    Ok(Some(reference))
}

const BOOT_REFERENCE_ROOT: &str = "$boot";

/// Lowers one source boot reference into the existing categorical expression
/// path form. `$boot` is not a source identifier, so an author cannot forge
/// this reserved namespace through ordinary path syntax.
#[must_use]
pub fn boot_reference_tree(reference: &crate::deployment::BootReference, ty: DataType) -> Tree {
    let (kind, name) = match reference {
        crate::deployment::BootReference::Environment(name) => ("env", name.as_str()),
        crate::deployment::BootReference::Secret(reference) => ("secret", reference.as_str()),
    };
    Tree {
        root: Expr::Path(vec![
            String::from(BOOT_REFERENCE_ROOT),
            String::from(kind),
            String::from(name),
        ]),
        ty,
    }
}

/// Reconstructs a boot reference from its categorical expression spelling.
///
/// # Errors
///
/// A path entering the reserved `$boot` root must have one exact, valid
/// three-segment form.
pub fn boot_reference(
    expression: &Expr,
) -> Result<Option<crate::deployment::BootReference>, crate::deployment::DeploymentError> {
    let Expr::Path(segments) = expression else {
        return Ok(None);
    };
    if segments
        .first()
        .is_none_or(|root| root != BOOT_REFERENCE_ROOT)
    {
        return Ok(None);
    }
    match segments.as_slice() {
        [_, kind, name] if kind == "env" => crate::deployment::EnvironmentName::new(name.clone())
            .map(crate::deployment::BootReference::Environment)
            .map(Some),
        [_, kind, name] if kind == "secret" => crate::deployment::SecretName::new(name.clone())
            .map(crate::deployment::BootReference::Secret)
            .map(Some),
        _ => Err(crate::deployment::DeploymentError::InvalidBootReference),
    }
}

/// Evaluates a compiled tree against runtime bindings.
///
/// # Errors
///
/// Value errors only: unknown bindings, arithmetic faults, dynamic
/// type mismatches, malformed time strings.
pub fn eval(tree: &Tree, bindings: &dyn Bindings) -> Result<EvalValue, Error> {
    eval_expr(&tree.root, bindings)
}

/// Evaluates a compiled tree against constants only — the boot-time
/// reduction used by initializer positions.
///
/// # Errors
///
/// Same as [`eval`]; a reference to a non-constant name is an error.
pub fn const_eval(tree: &Tree, consts: &BTreeMap<String, Value>) -> Result<Value, Error> {
    let bindings = value_bindings(consts);
    eval_expr(&tree.root, &bindings)?.into_value()
}

/// Shared conversion for materialized lexical, instance and state bindings.
/// Direct insertion avoids a collection/sort buffer for already unique keys.
pub(crate) fn value_bindings(values: &BTreeMap<String, Value>) -> BTreeMap<String, EvalValue> {
    let mut bindings = BTreeMap::new();
    for (name, value) in values {
        bindings.insert(name.clone(), EvalValue::from(value.clone()));
    }
    bindings
}

// ===== lexing =====

#[derive(Debug, Clone, PartialEq)]
enum Tok<'a> {
    Int(i64),
    Uint(u64),
    IntegerOverflow,
    FoldedSign,
    Double(f64),
    ResolvedNumber(Box<Expr>),
    Str(String),
    Ident(&'a str),
    True,
    False,
    Null,
    LParen,
    RParen,
    LBrack,
    RBrack,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    OptionalDot,
    OptionalIndex,
    TryAs,
    Question,
    Bang,
    Minus,
    Plus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    In,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
}

#[derive(Debug, Clone, PartialEq)]
struct Spanned<'a> {
    tok: Tok<'a>,
    range: Range<usize>,
    /// A whole literal already checked against its declared destination.
    declared_numeric: bool,
}

/// Apply the destination only to a whole literal. A computed operand inside
/// a collection (such as `data + 1`) retains its own expression types.
/// Work on tokens before converting magnitudes: i64::MIN and u64::MAX
/// cannot both be represented by the default signed literal carrier.
fn contextual_integer_tokens(
    tokens: &mut Vec<Spanned<'_>>,
    text: &str,
    expected: &DataType,
) -> Result<(), Diagnostic> {
    let mut work = vec![(0..tokens.len(), expected)];
    let mut folded_sign = false;
    let mut declared_atoms = Vec::new();
    while let Some((range, ty)) = work.pop() {
        let ty = without_optional_null(ty);
        let slice = &tokens[range.clone()];
        let (Some(first), Some(last)) = (slice.first(), slice.last()) else {
            continue;
        };
        if let Some((yes, no)) = conditional_arms(tokens, range.clone()) {
            work.push((yes, ty));
            work.push((no, ty));
            continue;
        }
        if last.tok == Tok::RParen
            && let Some(argument) = contextual_argument(slice)
        {
            work.push((range.start + argument..range.end - 1, ty));
            continue;
        }
        let literal = slice.len() == 1 || (slice.len() == 2 && first.tok == Tok::Minus);
        if literal && ty.is_numeric() {
            declared_atoms.push(range.end - 1);
        }
        if ty.is_numeric()
            && literal
            && matches!(
                last.tok,
                Tok::Int(_) | Tok::Uint(_) | Tok::IntegerOverflow | Tok::Double(_)
            )
            && !(matches!(ty, DataType::Integer(_)) && !matches!(last.tok, Tok::Double(_)))
            && !(ty == &DataType::Number && matches!(last.tok, Tok::Int(_) | Tok::Uint(_)))
        {
            let span = first.range.start..last.range.end;
            let digits = text[last.range.clone()].trim_end_matches('u');
            let negative = slice.len() == 2;
            let spelling = if negative {
                format!("-{digits}")
            } else {
                digits.into()
            };
            let mut value = checked_numeric_literal(&spelling, ty, span)?;
            if ty == &DataType::DOUBLE && matches!(last.tok, Tok::Double(_)) {
                continue; // Keep the original signed literal and its plan identity.
            }
            if negative {
                tokens[range.start].tok = Tok::FoldedSign;
                folded_sign = true;
                if let Value::Double(n) = &mut value
                    && *n == 0.0
                {
                    *n = -0.0;
                }
            }
            let mut root = Expr::Literal(value);
            if let Expr::Literal(v) = &root
                && literal_type(v) != *ty
            {
                root = Expr::As {
                    expr: Box::new(root),
                    target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(ty.clone())))),
                };
            }
            tokens[range.end - 1].tok = Tok::ResolvedNumber(Box::new(root));
            continue;
        }
        if let DataType::Integer(integer) = ty {
            let negative = match slice {
                [_] => false,
                [sign, _] if sign.tok == Tok::Minus => true,
                _ => continue,
            };
            if !matches!(last.tok, Tok::Int(_) | Tok::Uint(_) | Tok::IntegerOverflow) {
                continue;
            }
            let digits = text[last.range.clone()].trim_end_matches('u');
            let number = digits
                .parse::<i128>()
                .ok()
                .map(|n| if negative { -n } else { n });
            let (min, max) = match integer {
                IntegerType::Signed(w) => {
                    (-(1i128 << (w.bits() - 1)), (1i128 << (w.bits() - 1)) - 1)
                }
                IntegerType::Unsigned(w) => (0, (1i128 << w.bits()) - 1),
            };
            let Some(n) = number.filter(|n| (min..=max).contains(n)) else {
                let range = first.range.start..last.range.end;
                return Err(Diagnostic {
                    kind: DiagnosticKind::IntegerRange(*integer),
                    message: format!(
                        "this destination requires {ty}; integer literal `{}` falls outside {min} to {max}",
                        &text[range.clone()]
                    ),
                    range,
                });
            };
            // The natural carrier starts at 32 bits. Preserve a narrower
            // declared width in the executable tree after checking its bounds.
            if matches!(integer, IntegerType::Signed(w) | IntegerType::Unsigned(w) if w.bits() < 32)
            {
                let value = match integer {
                    IntegerType::Signed(_) => Value::Int(n as i64),
                    IntegerType::Unsigned(_) => Value::Uint(n as u64),
                };
                if negative {
                    tokens[range.start].tok = Tok::FoldedSign;
                    folded_sign = true;
                }
                tokens[range.end - 1].tok = Tok::ResolvedNumber(Box::new(Expr::As {
                    expr: Box::new(Expr::Literal(value)),
                    target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(ty.clone())))),
                }));
                continue;
            }
            // Retain the original unary node for a signed literal that
            // already fit: its shape is part of the semantic identity.
            let replacement = match integer {
                IntegerType::Signed(_) if negative && n != i128::from(i64::MIN) => {
                    Tok::Int((-n) as i64)
                }
                IntegerType::Signed(_) => Tok::Int(n as i64),
                IntegerType::Unsigned(_) => Tok::Uint(n as u64),
            };
            if negative
                && (n == i128::from(i64::MIN) || matches!(integer, IntegerType::Unsigned(_)))
            {
                tokens[range.start].tok = Tok::FoldedSign;
                folded_sign = true;
            }
            tokens[range.end - 1].tok = replacement;
            continue;
        }
        // Only a literal container passes its element expectation inward.
        // Brackets belonging to indices, calls or compound expressions do not.
        let (element, map) = match (ty, &first.tok, &last.tok) {
            (DataType::Array(a), Tok::LBrack, Tok::RBrack) => (a.element(), false),
            (DataType::Bytes(_), Tok::LBrack, Tok::RBrack) => (&DataType::BYTE, false),
            (DataType::Map(m), Tok::LBrace, Tok::RBrace) => (m.value(), true),
            _ => continue,
        };
        let mut nesting = 0usize;
        let mut start = range.start + 1;
        let mark = work.len();
        for i in range.start + 1..range.end {
            let token = &tokens[i].tok;
            if nesting == 0 && (token == &Tok::Comma || i + 1 == range.end) {
                let value = if map { start + 2 } else { start };
                if value < i
                    && (!map
                        || matches!(tokens[start].tok, Tok::Str(_))
                            && tokens[start + 1].tok == Tok::Colon)
                {
                    work.push((value..i, element));
                }
                start = i + 1;
            } else {
                match token {
                    Tok::LBrace | Tok::LBrack | Tok::LParen => nesting += 1,
                    Tok::RBrace | Tok::RBrack | Tok::RParen if nesting == 0 => {
                        work.truncate(mark);
                        break;
                    }
                    Tok::RBrace | Tok::RBrack | Tok::RParen => nesting -= 1,
                    _ => {}
                }
            }
        }
    }
    for at in declared_atoms {
        tokens[at].declared_numeric = true;
    }
    if folded_sign {
        tokens.retain(|token| token.tok != Tok::FoldedSign);
    }
    Ok(())
}

fn conditional_arms(
    tokens: &[Spanned<'_>],
    range: Range<usize>,
) -> Option<(Range<usize>, Range<usize>)> {
    let mut depth = 0usize;
    let mut conditionals = 0usize;
    let mut first = 0;
    for i in range.clone() {
        match tokens[i].tok {
            Tok::LParen | Tok::LBrace | Tok::LBrack | Tok::OptionalIndex => depth += 1,
            Tok::RParen | Tok::RBrace | Tok::RBrack => depth = depth.checked_sub(1)?,
            Tok::Question if depth == 0 => {
                if conditionals == 0 {
                    first = i;
                }
                conditionals += 1;
            }
            Tok::Colon if depth == 0 && conditionals > 0 => {
                conditionals -= 1;
                if conditionals == 0 {
                    return Some((first + 1..i, i + 1..range.end));
                }
            }
            _ => {}
        }
    }
    None
}

// Propagate through whole-expression parentheses or the final .orValue()
// of a receiver. An outer operator or function still owns its operands.
fn contextual_argument(tokens: &[Spanned<'_>]) -> Option<usize> {
    let mut depth = 0usize;
    let mut argument = None;
    for (i, token) in tokens.iter().enumerate() {
        match token.tok {
            Tok::LParen | Tok::LBrack | Tok::LBrace | Tok::OptionalIndex => {
                if depth == 0 {
                    argument = (token.tok == Tok::LParen
                        && (i == 0
                            || i >= 2
                                && tokens[i - 2].tok == Tok::Dot
                                && tokens[i - 1].tok == Tok::Ident("orValue")))
                    .then_some(i + 1);
                }
                depth += 1;
            }
            Tok::RParen | Tok::RBrace | Tok::RBrack => depth = depth.checked_sub(1)?,
            Tok::Ident("is")
                if depth == 0
                    && i > 0
                    && !matches!(tokens[i - 1].tok, Tok::Dot | Tok::OptionalDot) =>
            {
                return None;
            }
            Tok::Ident(_) | Tok::Dot | Tok::OptionalDot | Tok::TryAs => {}
            _ if depth == 0 => return None,
            _ => {}
        }
    }
    argument.filter(|_| depth == 0)
}

fn checked_numeric_literal(
    text: &str,
    ty: &DataType,
    range: Range<usize>,
) -> Result<Value, Diagnostic> {
    use crate::datatype::numeric;
    // A float literal is not a decimal128 declaration. Insignificant
    // fractional zeros do not consume that domain's coefficient budget.
    let digits = if matches!(ty, DataType::Float(_)) && text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text
    };
    let exact = numeric::exact_text(digits);
    if let Some(input) = &exact
        && let Some(output) = numeric::convert(input.clone(), &DataType::Number, ty)
    {
        return Ok(output);
    }
    // The exact expansion of a binary64 can have up to 1074 fractional
    // places, even when its shortest rendering is a single digit. Only the
    // source checker needs this comparison; packets carry the resolved bits.
    if let DataType::Float(width) = ty
        && let Some(out) = numeric::float_candidate(digits, *width)
        && out.is_finite()
        && digits.bytes().filter(u8::is_ascii_digit).count()
            > crate::datatype::DECIMAL_MAX_DIGITS as usize
    {
        let expansion = format!("{out:.1074}");
        if digits == expansion.trim_end_matches('0').trim_end_matches('.') {
            return Ok(Value::Double(out));
        }
    }
    // An authored literal can also denote the double which is itself
    // exactly that narrower float. Do not use an arbitrary rounded double
    // as the bridge: the digits must first survive the conversion to double.
    if matches!(ty, DataType::Float(w) if *w != crate::datatype::FloatType::Binary64)
        && let Some(input) = exact
        && let Some(wide) = numeric::convert(input, &DataType::Number, &DataType::DOUBLE)
        && ty.accepts(&wide)
    {
        return Ok(wide);
    }
    let found = if text.contains(['.', 'e', 'E']) {
        "decimal literal"
    } else {
        "integer literal"
    };
    let candidate = if let DataType::Float(width) = ty
        && let Some(out) = numeric::float_candidate(text, *width)
    {
        let rendered = match width {
            crate::datatype::FloatType::Binary32 => (out as f32).to_string(),
            crate::datatype::FloatType::Binary64 => out.to_string(),
            crate::datatype::FloatType::Binary16 => numeric::float_spelling(out, *width),
        };
        format!("; it would become {rendered}; use double or decimal if appropriate")
    } else {
        String::new()
    };
    Err(Diagnostic {
        kind: DiagnosticKind::NumericLiteral(Box::new(ty.clone())),
        message: format!(
            "this destination requires {ty}; {found} `{text}` does not fit{candidate}"
        ),
        range,
    })
}

fn lex(text: &str) -> Result<Vec<Spanned<'_>>, Vec<Diagnostic>> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let start = pos;
        let byte = bytes[pos];
        let tok = match byte {
            b' ' | b'\t' | b'\r' | b'\n' => {
                pos += 1;
                continue;
            }
            // Host trivia is trivia HERE too (one authority,
            // D-2026-08-13-1 review round): `//` per expr-spec, and
            // the host's `/* … */` so a commented spelling shares
            // the compiled form (and so the hash) of the plain one.
            // The FACT of the comment comes from the one primitive.
            b'/' if let Some(comment) = crate::trivia::comment_at(text, pos) => {
                if !comment.terminated {
                    return Err(vec![Diagnostic {
                        kind: DiagnosticKind::General,
                        message: String::from("this block comment never closes"),
                        range: pos..text.len(),
                    }]);
                }
                pos = comment.end;
                continue;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
                match &text[start..pos] {
                    "as" if bytes.get(pos) == Some(&b'?') => {
                        pos += 1;
                        Tok::TryAs
                    }
                    "true" => Tok::True,
                    "false" => Tok::False,
                    "null" => Tok::Null,
                    "in" => Tok::In,
                    word => Tok::Ident(word),
                }
            }
            b'0'..=b'9' => {
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                if pos < bytes.len() && bytes[pos] == b'u' {
                    let value = text[start..pos]
                        .parse()
                        .map_or(Tok::IntegerOverflow, Tok::Uint);
                    pos += 1;
                    value
                } else if pos + 1 < bytes.len()
                    && bytes[pos] == b'.'
                    && bytes[pos + 1].is_ascii_digit()
                {
                    pos += 1;
                    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        pos += 1;
                    }
                    let value = text[start..pos].parse().map_err(|_| {
                        vec![Diagnostic {
                            kind: DiagnosticKind::General,
                            message: String::from("malformed double literal"),
                            range: start..pos,
                        }]
                    })?;
                    Tok::Double(value)
                } else {
                    text[start..pos]
                        .parse()
                        .map_or(Tok::IntegerOverflow, Tok::Int)
                }
            }
            quote @ (b'"' | b'\'') => {
                pos += 1;
                let mut value = String::new();
                loop {
                    if pos >= bytes.len() {
                        return Err(vec![Diagnostic {
                            kind: DiagnosticKind::General,
                            message: String::from("unterminated string"),
                            range: start..pos,
                        }]);
                    }
                    let current = bytes[pos];
                    if current == quote {
                        pos += 1;
                        break;
                    }
                    if matches!(current, b'\r' | b'\n') {
                        return Err(vec![Diagnostic {
                            kind: DiagnosticKind::General,
                            message: String::from(
                                "an ordinary Rastok expression string cannot cross a physical line",
                            ),
                            range: start..pos,
                        }]);
                    }
                    if current == b'\\' {
                        pos += 1;
                        let escaped = *bytes.get(pos).ok_or_else(|| {
                            vec![Diagnostic {
                                kind: DiagnosticKind::General,
                                message: String::from("unterminated escape"),
                                range: start..pos,
                            }]
                        })?;
                        if matches!(escaped, b'\r' | b'\n') {
                            return Err(vec![Diagnostic {
                                kind: DiagnosticKind::General,
                                message: String::from(
                                    "a backslash cannot continue an ordinary Rastok expression string",
                                ),
                                range: start..pos,
                            }]);
                        }
                        value.push(match escaped {
                            b'n' => '\n',
                            b't' => '\t',
                            b'r' => '\r',
                            b'\\' => '\\',
                            b'\'' => '\'',
                            b'"' => '"',
                            other => {
                                return Err(vec![Diagnostic {
                                    kind: DiagnosticKind::General,
                                    message: format!(
                                        "unsupported escape `\\{}`",
                                        char::from(other)
                                    ),
                                    range: pos - 1..pos + 1,
                                }]);
                            }
                        });
                        pos += 1;
                    } else {
                        let character = text[pos..].chars().next().unwrap_or('\u{fffd}');
                        value.push(character);
                        pos += character.len_utf8();
                    }
                }
                Tok::Str(value)
            }
            b'(' => one(&mut pos, Tok::LParen),
            b')' => one(&mut pos, Tok::RParen),
            b'[' if bytes.get(pos + 1) == Some(&b'?') => {
                pos += 2;
                Tok::OptionalIndex
            }
            b'[' => one(&mut pos, Tok::LBrack),
            b']' => one(&mut pos, Tok::RBrack),
            b'{' => one(&mut pos, Tok::LBrace),
            b'}' => one(&mut pos, Tok::RBrace),
            b',' => one(&mut pos, Tok::Comma),
            b':' => one(&mut pos, Tok::Colon),
            b'.' if bytes.get(pos + 1) == Some(&b'?') => {
                pos += 2;
                Tok::OptionalDot
            }
            b'.' => one(&mut pos, Tok::Dot),
            b'?' => one(&mut pos, Tok::Question),
            b'!' => {
                if bytes.get(pos + 1) == Some(&b'=') {
                    pos += 2;
                    Tok::NotEq
                } else {
                    one(&mut pos, Tok::Bang)
                }
            }
            b'-' => one(&mut pos, Tok::Minus),
            b'+' => one(&mut pos, Tok::Plus),
            b'*' => one(&mut pos, Tok::Star),
            b'/' => one(&mut pos, Tok::Slash),
            b'%' => one(&mut pos, Tok::Percent),
            b'=' => {
                if bytes.get(pos + 1) == Some(&b'=') {
                    pos += 2;
                    Tok::EqEq
                } else {
                    return Err(vec![Diagnostic {
                        kind: DiagnosticKind::General,
                        message: String::from("assignment is not an expression"),
                        range: pos..pos + 1,
                    }]);
                }
            }
            b'<' => {
                if bytes.get(pos + 1) == Some(&b'=') {
                    pos += 2;
                    Tok::Le
                } else {
                    one(&mut pos, Tok::Lt)
                }
            }
            b'>' => {
                if bytes.get(pos + 1) == Some(&b'=') {
                    pos += 2;
                    Tok::Ge
                } else {
                    one(&mut pos, Tok::Gt)
                }
            }
            b'&' => {
                if bytes.get(pos + 1) == Some(&b'&') {
                    pos += 2;
                    Tok::AndAnd
                } else {
                    return Err(vec![Diagnostic {
                        kind: DiagnosticKind::General,
                        message: String::from("`&` is not a Rastok expression operator"),
                        range: pos..pos + 1,
                    }]);
                }
            }
            b'|' => {
                if bytes.get(pos + 1) == Some(&b'|') {
                    pos += 2;
                    Tok::OrOr
                } else {
                    return Err(vec![Diagnostic {
                        kind: DiagnosticKind::General,
                        message: String::from("`|` is not a Rastok expression operator"),
                        range: pos..pos + 1,
                    }]);
                }
            }
            _ => {
                let character = text[pos..].chars().next().unwrap_or('\u{fffd}');
                return Err(vec![Diagnostic {
                    kind: DiagnosticKind::General,
                    message: format!(
                        "the character `{character}` is not part of the Rastok expression grammar"
                    ),
                    range: pos..pos + character.len_utf8(),
                }]);
            }
        };
        tokens.push(Spanned {
            tok,
            range: start..pos,
            declared_numeric: false,
        });
    }
    Ok(tokens)
}

fn one<'a>(pos: &mut usize, tok: Tok<'a>) -> Tok<'a> {
    *pos += 1;
    tok
}

// ===== parsing =====

/// Only a source literal can take its peer's type. Keep its token range
/// until both operands are known; a binding never becomes a literal here.
enum PeerOperand {
    Integer(Range<usize>),
    Parsed(Expr),
}

#[derive(Clone, Copy)]
enum PeerContext<'a> {
    Comparison(BinaryOp),
    Conditional(&'a Expr),
    Arithmetic,
}

fn comparison(token: Option<&Tok<'_>>) -> Option<BinaryOp> {
    Some(match token? {
        Tok::EqEq => BinaryOp::Eq,
        Tok::NotEq => BinaryOp::Ne,
        Tok::Lt => BinaryOp::Lt,
        Tok::Le => BinaryOp::Le,
        Tok::Gt => BinaryOp::Gt,
        Tok::Ge => BinaryOp::Ge,
        Tok::In => BinaryOp::In,
        _ => return None,
    })
}

fn ends_operand(token: Option<&Tok<'_>>) -> bool {
    matches!(
        token,
        None | Some(Tok::Colon | Tok::Comma | Tok::RParen | Tok::RBrace | Tok::RBrack)
    )
}

struct ExprParser<'t, 'a> {
    tokens: &'t [Spanned<'a>],
    pos: usize,
    text: &'a str,
    signature: &'t Signature,
    // Only diagnostics use these ranges. A boxed operand stays at the same
    // address when its parent moves; no source position enters the plan.
    memberships: &'t mut Vec<(*const Expr, Range<usize>)>,
    /// Production-nesting depth — the recursion guard. Bounded at
    /// the expression budget so a parenthesis tower or a unary chain
    /// refuses by name instead of overflowing the parser's stack;
    /// grouping does not create AST depth, so the bound is
    /// conservative for adversarial shapes, never for real programs.
    depth: usize,
}

impl<'a> ExprParser<'_, 'a> {
    fn case_comparison_hint(&self, root: &Expr) -> Option<String> {
        if self.peek() != Some(&Tok::LBrace) || self.tokens.get(self.pos + 1)?.tok != Tok::RBrace {
            return None;
        }
        let mut comparison = root;
        while let Expr::Binary {
            op: BinaryOp::And | BinaryOp::Or,
            right,
            ..
        } = comparison
        {
            comparison = right;
        }
        let Expr::Binary {
            op: op @ (BinaryOp::Eq | BinaryOp::Ne),
            left,
            right,
            ..
        } = comparison
        else {
            return None;
        };
        let (Expr::Path(path), Expr::Path(case)) = (left.as_ref(), right.as_ref()) else {
            return None;
        };
        let [case] = case.as_slice() else {
            return None;
        };
        let DataType::TaggedUnion(union) = check(left, self.signature, None).ok()? else {
            return None;
        };
        if !union
            .cases()
            .iter()
            .any(|candidate| candidate.name() == case)
        {
            return None;
        }
        let test = format!("{} is {case}", path.join("."));
        let suggestion = if *op == BinaryOp::Ne {
            format!("!({test})")
        } else {
            test
        };
        Some(format!(
            "a tagged case is tested with `is`: write `{suggestion}`"
        ))
    }

    fn peek(&self) -> Option<&Tok<'a>> {
        self.tokens.get(self.pos).map(|spanned| &spanned.tok)
    }

    fn bump(&mut self) -> Option<&Spanned<'a>> {
        let token = self.tokens.get(self.pos);
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn eat(&mut self, tok: &Tok<'a>) -> bool {
        if self.peek() == Some(tok) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn fail(&self, message: impl Into<String>) -> Diagnostic {
        let range = self
            .tokens
            .get(self.pos)
            .map_or(self.text.len()..self.text.len(), |token| {
                token.range.clone()
            });
        Diagnostic {
            kind: DiagnosticKind::General,
            message: message.into(),
            range,
        }
    }

    fn expect(&mut self, tok: &Tok<'a>, what: &str) -> Result<(), Diagnostic> {
        if self.eat(tok) {
            Ok(())
        } else {
            Err(self.fail(format!("expected {what}")))
        }
    }

    /// One step deeper into the productions; refuses past the budget.
    /// Each SYNTACTIC nesting level counts exactly once — `ternary`
    /// counts (every nesting construct re-enters it through
    /// `primary`), and `unary` counts only when an operator actually
    /// nests, so the visible budget is the real one.
    fn descend(&mut self) -> Result<(), Diagnostic> {
        self.depth += 1;
        if self.depth > MAX_EXPRESSION_DEPTH {
            return Err(Diagnostic {
                kind: DiagnosticKind::TooDeep { depth: self.depth },
                message: String::from("the expression nests deeper than the expression budget"),
                range: self
                    .tokens
                    .get(self.pos)
                    .map_or(0..self.text.len(), |token| token.range.clone()),
            });
        }
        Ok(())
    }

    fn ternary(&mut self) -> Result<Expr, Diagnostic> {
        self.descend()?;
        let result = self.ternary_inner();
        self.depth -= 1;
        result
    }

    fn ternary_inner(&mut self) -> Result<Expr, Diagnostic> {
        let cond = self.or()?;
        if self.eat(&Tok::Question) {
            return self.ternary_arms(cond);
        }
        Ok(cond)
    }

    fn ternary_arms(&mut self, cond: Expr) -> Result<Expr, Diagnostic> {
        let yes = if let Some(n) = self.take_integer_before(|t| t == Some(&Tok::Colon)) {
            PeerOperand::Integer(n)
        } else {
            PeerOperand::Parsed(self.under_true_fact(&cond, |parser| parser.or())?)
        };
        self.expect(&Tok::Colon, "`:`")?;
        self.descend()?;
        let no = if let Some(n) = self.take_integer_before(ends_operand) {
            PeerOperand::Integer(n)
        } else {
            PeerOperand::Parsed(self.ternary_inner()?)
        };
        self.depth -= 1;
        let (then, otherwise) = self.peer_operands(yes, no, PeerContext::Conditional(&cond))?;
        Ok(Expr::Ternary {
            cond: Box::new(cond),
            then: Box::new(then),
            otherwise: Box::new(otherwise),
        })
    }

    fn or(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.and()?;
        while self.eat(&Tok::OrOr) {
            let right = self.and()?;
            left = binary(BinaryOp::Or, left, right);
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.relation()?;
        while self.eat(&Tok::AndAnd) {
            let right = self.under_true_fact(&left, |parser| parser.relation())?;
            left = binary(BinaryOp::And, left, right);
        }
        Ok(left)
    }

    /// A suffix resolves its target during parsing, before the later tree
    /// check. Give that resolution the same positive facts as evaluation.
    /// Keep the cloned scope out of ordinary recursive parser frames.
    fn under_true_fact(
        &mut self,
        predicate: &Expr,
        parse: impl FnOnce(&mut ExprParser<'_, 'a>) -> Result<Expr, Diagnostic>,
    ) -> Result<Expr, Diagnostic> {
        let signature = self.signature.narrowed_by(predicate);
        let mut scoped = ExprParser {
            tokens: self.tokens,
            pos: self.pos,
            text: self.text,
            signature: &signature,
            memberships: self.memberships,
            depth: self.depth,
        };
        let result = parse(&mut scoped);
        self.pos = scoped.pos;
        self.depth = scoped.depth;
        result
    }

    fn relation(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let mut left = if let Some(n) = self.take_integer_before(|t| comparison(t).is_some()) {
            let op = comparison(self.peek()).ok_or_else(|| self.fail("expected a comparison"))?;
            self.compare_peer(start, PeerOperand::Integer(n), op)?
        } else {
            self.addition()?
        };
        loop {
            if matches!(self.peek(), Some(Tok::Ident("is"))) {
                left = self.is_suffix(left)?;
                continue;
            }
            let Some(op) = comparison(self.peek()) else {
                return Ok(left);
            };
            left = self.compare_peer(start, PeerOperand::Parsed(left), op)?;
        }
    }

    fn compare_peer(
        &mut self,
        start: usize,
        left: PeerOperand,
        op: BinaryOp,
    ) -> Result<Expr, Diagnostic> {
        self.pos += 1;
        let right = if let Some(n) = self.take_integer_before(|t| {
            ends_operand(t)
                || comparison(t).is_some()
                || matches!(t, Some(Tok::AndAnd | Tok::OrOr | Tok::Question))
        }) {
            PeerOperand::Integer(n)
        } else {
            PeerOperand::Parsed(self.addition()?)
        };
        let (left, right) = self.peer_operands(left, right, PeerContext::Comparison(op))?;
        let expr = binary(op, left, right);
        if let Expr::Binary {
            op: BinaryOp::In,
            left,
            ..
        } = &expr
        {
            self.memberships.push((
                core::ptr::from_ref(left.as_ref()),
                self.tokens[start].range.start..self.tokens[self.pos - 1].range.end,
            ));
        }
        Ok(expr)
    }

    fn peer_operands(
        &self,
        left: PeerOperand,
        right: PeerOperand,
        context: PeerContext<'_>,
    ) -> Result<(Expr, Expr), Diagnostic> {
        let literal_for = |range: Range<usize>, peer: &Expr, sig: &Signature| {
            let ty = self.peer_type(peer, sig);
            let expected = match context {
                PeerContext::Comparison(BinaryOp::Eq | BinaryOp::Ne) => {
                    ty.as_ref().map(without_optional_null)
                }
                PeerContext::Comparison(BinaryOp::In) => ty.as_ref().and_then(membership_member),
                _ => ty.as_ref(),
            };
            let declared = self.tokens[range.end - 1].declared_numeric;
            let value = self.literal_with_peer(range, expected, sig)?;
            Ok::<_, Diagnostic>(if matches!(context, PeerContext::Conditional(_)) {
                // Keep the existing width witness when it is a widening;
                // a peer may not narrow a literal that already has a destination.
                let peer = ty.as_ref().filter(|p| {
                    !declared || check(&value, sig, None).is_ok_and(|v| v.is_assignable_to(p))
                });
                integer_arm(value, peer, sig)
            } else {
                value
            })
        };
        match (left, right) {
            (PeerOperand::Parsed(left), PeerOperand::Parsed(right)) => Ok((left, right)),
            (PeerOperand::Integer(n), PeerOperand::Parsed(right)) => {
                Ok((literal_for(n, &right, self.signature)?, right))
            }
            (PeerOperand::Parsed(left), PeerOperand::Integer(n)) => {
                let narrowed;
                let sig = if let PeerContext::Conditional(cond) = context {
                    narrowed = self.signature.narrowed_by(cond);
                    &narrowed
                } else {
                    self.signature
                };
                let right = literal_for(n, &left, sig)?;
                Ok((left, right))
            }
            (PeerOperand::Integer(a), PeerOperand::Integer(b)) => {
                if [&a, &b]
                    .iter()
                    .any(|r| matches!(self.tokens[r.end - 1].tok, Tok::Double(_)))
                {
                    let left = self.integer_operand(a, None)?;
                    let right = literal_for(b, &left, self.signature)?;
                    return Ok((left, right));
                }
                let unsigned = [&a, &b].iter().any(|r| {
                    matches!(self.tokens[r.end - 1].tok, Tok::Uint(_))
                        || self.text[self.tokens[r.end - 1].range.clone()].ends_with('u')
                });
                let carrier = if unsigned
                    && [&a, &b].iter().any(|r| {
                        self.text[self.tokens[r.end - 1].range.clone()]
                            .trim_end_matches('u')
                            .parse::<u64>()
                            .is_ok_and(|n| n > u64::from(u32::MAX))
                    }) {
                    DataType::ULONG
                } else if unsigned {
                    DataType::UINT
                } else {
                    DataType::LONG
                };
                let a = self.integer_operand(a, Some(&carrier))?;
                let b = self.integer_operand(b, Some(&carrier))?;
                if matches!(context, PeerContext::Conditional(_))
                    && !unsigned
                    && [&a, &b]
                        .iter()
                        .any(|v| check(v, self.signature, None) == Ok(DataType::LONG))
                {
                    Ok((
                        integer_arm(a, Some(&carrier), self.signature),
                        integer_arm(b, Some(&carrier), self.signature),
                    ))
                } else {
                    Ok((a, b))
                }
            }
        }
    }

    fn addition(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.multiplication()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Plus) => BinaryOp::Add,
                Some(Tok::Minus) => BinaryOp::Sub,
                _ => {
                    return match left {
                        PeerOperand::Parsed(expr) => Ok(expr),
                        PeerOperand::Integer(range) => self.integer_operand(range, None),
                    };
                }
            };
            self.pos += 1;
            let right = self.multiplication()?;
            let (a, b) = self.peer_operands(left, right, PeerContext::Arithmetic)?;
            left = PeerOperand::Parsed(binary(op, a, b));
        }
    }

    fn multiplication(&mut self) -> Result<PeerOperand, Diagnostic> {
        let mut left = self.arithmetic_operand()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Star) => BinaryOp::Mul,
                Some(Tok::Slash) => BinaryOp::Div,
                Some(Tok::Percent) => BinaryOp::Rem,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.arithmetic_operand()?;
            let (a, b) = self.peer_operands(left, right, PeerContext::Arithmetic)?;
            left = PeerOperand::Parsed(binary(op, a, b));
        }
    }

    fn arithmetic_operand(&mut self) -> Result<PeerOperand, Diagnostic> {
        if let Some(range) = self.take_integer_before(|t| {
            ends_operand(t)
                || comparison(t).is_some()
                || matches!(
                    t,
                    Some(
                        Tok::Plus
                            | Tok::Minus
                            | Tok::Star
                            | Tok::Slash
                            | Tok::Percent
                            | Tok::AndAnd
                            | Tok::OrOr
                            | Tok::Question
                    )
                )
        }) {
            Ok(PeerOperand::Integer(range))
        } else {
            self.unary().map(PeerOperand::Parsed)
        }
    }

    /// Preserve the source digits until the consuming context is known.
    fn literal_range(&self, mut r: Range<usize>) -> Option<Range<usize>> {
        while r.len() >= 3
            && self.tokens[r.start].tok == Tok::LParen
            && self.tokens[r.end - 1].tok == Tok::RParen
        {
            r.start += 1;
            r.end -= 1;
        }
        ((r.len() == 1 || r.len() == 2 && self.tokens[r.start].tok == Tok::Minus)
            && matches!(
                self.tokens[r.end - 1].tok,
                Tok::Int(_) | Tok::Uint(_) | Tok::IntegerOverflow | Tok::Double(_)
            ))
        .then_some(r)
    }

    fn unary(&mut self) -> Result<Expr, Diagnostic> {
        // A unary chain recurses without ever re-entering `ternary`,
        // so an actual operator counts one level; the plain
        // fall-through to `postfix` is not a nesting and counts
        // nothing — one unit per syntactic level, everywhere.
        if matches!(self.peek(), Some(Tok::Bang | Tok::Minus)) {
            self.descend()?;
            let result = self.unary_inner();
            self.depth -= 1;
            return result;
        }
        self.postfix()
    }

    fn unary_inner(&mut self) -> Result<Expr, Diagnostic> {
        if self.eat(&Tok::Bang) {
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(self.unary()?),
            });
        }
        if self.eat(&Tok::Minus) {
            return Ok(Expr::Unary {
                op: UnaryOp::Neg,
                expr: Box::new(self.unary()?),
            });
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let mut expr = self.primary()?;
        loop {
            if matches!(self.peek(), Some(Tok::Dot | Tok::OptionalDot)) {
                expr = self.select_member(expr)?;
            } else if matches!(self.peek(), Some(Tok::LBrack | Tok::OptionalIndex)) {
                expr = self.index_suffix(expr)?;
            } else if matches!(self.peek(), Some(Tok::Ident("as") | Tok::TryAs)) {
                expr = self.as_suffix(expr, start)?;
            } else {
                return Ok(expr);
            }
        }
    }

    fn index_suffix(&mut self, receiver: Expr) -> Result<Expr, Diagnostic> {
        let optional = self.peek() == Some(&Tok::OptionalIndex);
        self.pos += 1;
        let index = self.ternary()?;
        self.expect(&Tok::RBrack, "`]`")?;
        Ok(if optional {
            Expr::Call {
                function: Function::OptionalIndex,
                args: vec![receiver, index],
            }
        } else {
            Expr::Index {
                base: Box::new(receiver),
                index: Box::new(index),
            }
        })
    }

    fn select_member(&mut self, mut receiver: Expr) -> Result<Expr, Diagnostic> {
        let optional = self.peek() == Some(&Tok::OptionalDot);
        self.pos += 1;
        let Some(Tok::Ident(member)) = self.peek().cloned() else {
            return Err(self.fail("expected a member name after `.`"));
        };
        self.pos += 1;
        if optional {
            return Ok(Expr::Call {
                function: Function::OptionalMember,
                args: vec![receiver, Expr::Literal(Value::String(String::from(member)))],
            });
        }
        if self.peek() != Some(&Tok::LParen) {
            if let Expr::Path(segments) = &mut receiver {
                segments.push(String::from(member));
                return Ok(receiver);
            }
            return Ok(Expr::Call {
                function: Function::Member,
                args: vec![receiver, Expr::Literal(Value::String(String::from(member)))],
            });
        }
        self.member_call(receiver, member)
    }

    fn member_call(&mut self, receiver: Expr, member: &str) -> Result<Expr, Diagnostic> {
        let function = match member {
            "contains" => Function::Contains,
            "startsWith" => Function::StartsWith,
            "endsWith" => Function::EndsWith,
            "orValue" => Function::OrValue,
            _ => {
                return Err(self.fail(format!(
                    "method call `.{member}()` is outside this build's subset"
                )));
            }
        };
        self.pos += 1;
        if function == Function::OrValue
            && let Some(literal) = self.take_integer_before(|next| next == Some(&Tok::RParen))
        {
            let ty = self
                .peer_type(&receiver, self.signature)
                .and_then(|ty| present_type(&ty));
            let default = self.literal_with_peer(literal, ty.as_ref(), self.signature)?;
            self.pos += 1; // the closing parenthesis matched above
            return Ok(Expr::Call {
                function,
                args: vec![receiver, default],
            });
        }
        let mut args = self.call_arguments()?;
        args.insert(0, receiver);
        Ok(Expr::Call { function, args })
    }

    /// Hold a whole integer spelling until its peer supplies the type. A
    /// computed operand, even `1 + 2`, must go through ordinary checking.
    /// The span is in tokens so both integer extremes use the declaration
    /// rule before the untyped signed carrier can overflow.
    fn take_integer_before(
        &mut self,
        ends: impl FnOnce(Option<&Tok<'a>>) -> bool,
    ) -> Option<Range<usize>> {
        let mut at = self.pos;
        let tok = |i| self.tokens.get(i).map(|t: &Spanned<'_>| &t.tok);
        while tok(at) == Some(&Tok::LParen) {
            at += 1;
            if self.depth + at - self.pos > MAX_EXPRESSION_DEPTH {
                return None;
            }
        }
        let groups = at - self.pos;
        let start = at;
        let negative = tok(at) == Some(&Tok::Minus);
        at += usize::from(negative);
        if !matches!(
            tok(at),
            Some(Tok::Int(_) | Tok::Uint(_) | Tok::IntegerOverflow | Tok::Double(_))
        ) || self.depth + groups + usize::from(negative) > MAX_EXPRESSION_DEPTH
        {
            return None;
        }
        at += 1;
        let end = at;
        for _ in 0..groups {
            if tok(at) != Some(&Tok::RParen) {
                return None;
            }
            at += 1;
        }
        if !ends(tok(at)) {
            return None;
        }
        self.pos = at;
        Some(start..end)
    }

    fn literal_with_peer(
        &self,
        range: Range<usize>,
        expected: Option<&DataType>,
        signature: &Signature,
    ) -> Result<Expr, Diagnostic> {
        match self.integer_operand(range.clone(), expected) {
            Ok(value) => Ok(value),
            Err(error) => {
                let Ok(original) = self.integer_operand(range, None) else {
                    return Err(error);
                };
                let ty = self.peer_type(&original, signature);
                if ty
                    .as_ref()
                    .zip(expected)
                    .is_some_and(|(literal, peer)| literal.common_numeric_type(peer).is_some())
                {
                    Ok(original)
                } else {
                    Err(error)
                }
            }
        }
    }

    fn integer_operand(
        &self,
        range: Range<usize>,
        expected: Option<&DataType>,
    ) -> Result<Expr, Diagnostic> {
        let declared = self.tokens[range.end - 1].declared_numeric;
        let mut tokens = self.tokens[range].to_vec();
        if let Some(ty) = expected.filter(|t| !declared && t.is_numeric()) {
            contextual_integer_tokens(&mut tokens, self.text, ty)?;
        }
        ExprParser {
            tokens: &tokens,
            pos: 0,
            text: self.text,
            signature: self.signature,
            memberships: &mut Vec::new(),
            depth: self.depth,
        }
        .unary()
    }

    fn peer_type(&self, peer: &Expr, signature: &Signature) -> Option<DataType> {
        // A comparison chain already has a boolean left operand. Do not
        // walk an ever longer prefix before the parser reaches its depth gate.
        if matches!(
            peer,
            Expr::Binary {
                op: BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::In,
                ..
            }
        ) {
            return Some(DataType::Bool);
        }
        if structural_depth(peer) > MAX_EXPRESSION_DEPTH {
            return None;
        }
        // A peer can itself contain a contextual enum symbol, e.g.
        // `(status == Done ? u : v) == 7`. Resolve on a copy only when
        // needed; the normal check still owns all diagnostics on the source.
        check(peer, signature, None).ok().or_else(|| {
            let mut resolved = peer.clone();
            resolve_contextual_literals(&mut resolved, signature, None, self.text).ok()?;
            check(&resolved, signature, None).ok()
        })
    }

    // Keep narrowing's resolved `DataType` locals out of the recursive hot
    // frames (`relation`/`postfix`). The parser's exact 128-level guard is a
    // stack-safety contract, so an unused suffix must not enlarge every
    // ordinary parenthesized-expression frame.
    fn is_suffix(&mut self, expr: Expr) -> Result<Expr, Diagnostic> {
        self.pos += 1;
        let target = self.narrowing_target(&expr)?;
        Ok(Expr::Is {
            expr: Box::new(expr),
            target: Box::new(target),
        })
    }

    fn as_suffix(&mut self, expr: Expr, start: usize) -> Result<Expr, Diagnostic> {
        let optional = self.peek() == Some(&Tok::TryAs);
        let literal = self.literal_range(start..self.pos);
        self.pos += 1;
        let mut target = self.narrowing_target(&expr)?;
        if let (Some(tokens), NarrowTarget::Type(t)) = (literal, &target)
            && matches!(t.ty(), DataType::Float(_))
        {
            let last = &self.tokens[tokens.end - 1];
            let digits = self.text[last.range.clone()].trim_end_matches('u');
            let written = if tokens.len() == 2 {
                format!("-{digits}")
            } else {
                digits.into()
            };
            let span = self.tokens[tokens.start].range.start..last.range.end;
            if let Err(mut error) = checked_numeric_literal(&written, t.ty(), span) {
                if optional {
                    let ty = nullable_result(t.ty().clone()).map_err(|reason| self.fail(reason))?;
                    return Ok(Expr::As {
                        expr: Box::new(Expr::Literal(Value::Null)),
                        target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(ty)))),
                    });
                }
                error.kind = DiagnosticKind::General;
                return Err(error);
            }
        }
        if let NarrowTarget::Type(target) = &mut target
            && let Some(source) = self.peer_type(&expr, self.signature)
            && source != *target.ty()
            && (source.is_numeric() && target.ty().is_numeric()
                || source.changes_carrier_to(target.ty()) && source.is_assignable_to(target.ty()))
        {
            **target = NarrowType::conversion(source, target.ty().clone());
        }
        let expr = Box::new(expr);
        let target = Box::new(target);
        Ok(if optional {
            Expr::TryAs { expr, target }
        } else {
            Expr::As { expr, target }
        })
    }

    fn narrowing_target(&mut self, expr: &Expr) -> Result<NarrowTarget, Diagnostic> {
        let (name, range) = self.narrowing_name()?;
        if name == "array" && self.eat(&Tok::Lt) {
            if self.narrowing_name()?.0 != "byte" {
                return Err(self.fail("use a named type for this array conversion"));
            }
            let ty = if self.eat(&Tok::Comma) {
                let Some(Tok::Int(n)) = self.bump().map(|t| &t.tok) else {
                    return Err(self.fail("expected a fixed byte length"));
                };
                let length = u32::try_from(*n)
                    .ok()
                    .and_then(|n| crate::datatype::ByteLength::new(n).ok())
                    .ok_or_else(|| self.fail("invalid fixed byte length"))?;
                DataType::Bytes(crate::datatype::BinaryType::Fixed(length))
            } else {
                DataType::BYTES
            };
            self.expect(&Tok::Gt, "`>`")?;
            return Ok(NarrowTarget::Type(Box::new(NarrowType::new(ty))));
        }
        if name == "string" && self.eat(&Tok::LParen) {
            let Some(Tok::Int(n)) = self.bump().map(|t| &t.tok) else {
                return Err(self.fail("expected a nonnegative character limit"));
            };
            let max = u32::try_from(*n).map_err(|_| self.fail("invalid character limit"))?;
            self.expect(&Tok::RParen, "`)`")?;
            return Ok(NarrowTarget::Type(Box::new(NarrowType::new(
                DataType::BoundedString(max),
            ))));
        }
        if name == "decimal" && self.eat(&Tok::LParen) {
            let Some(Tok::Int(p)) = self.bump().map(|t| &t.tok) else {
                return Err(self.fail("expected decimal precision"));
            };
            let precision =
                u32::try_from(*p).map_err(|_| self.fail("invalid decimal precision"))?;
            self.expect(&Tok::Comma, "`,`")?;
            let negative = self.eat(&Tok::Minus);
            let Some(Tok::Int(s)) = self.bump().map(|t| &t.tok) else {
                return Err(self.fail("expected decimal scale"));
            };
            let scale = i32::try_from(if negative { -*s } else { *s })
                .map_err(|_| self.fail("invalid decimal scale"))?;
            self.expect(&Tok::RParen, "`)`")?;
            let ty = crate::datatype::DecimalType::new(precision, scale)
                .map_err(|e| self.fail(e.to_string()))?;
            return Ok(NarrowTarget::Type(Box::new(NarrowType::new(
                DataType::Decimal(ty),
            ))));
        }
        self.resolve_narrow_target(expr, name, range)
    }

    fn narrowing_name(&mut self) -> Result<(&'a str, Range<usize>), Diagnostic> {
        match self.bump().cloned() {
            Some(Spanned {
                tok: Tok::Ident(name),
                range,
                ..
            }) => Ok((name, range)),
            _ => Err(self.fail("expected a named type or tagged-union case")),
        }
    }

    fn resolve_narrow_target(
        &self,
        expr: &Expr,
        name: &str,
        range: Range<usize>,
    ) -> Result<NarrowTarget, Diagnostic> {
        // A positive case test exposes the payload in this scope. An explicit
        // repeat of the same cast still names the case of the original union.
        if let Expr::Path(path) = expr
            && let Some(target) = self.signature.narrowed.get(&path.join("."))
            && matches!(target.as_ref(), NarrowTarget::Case { name: case, .. } if case == name)
        {
            return Ok((**target).clone());
        }
        let source = check(expr, self.signature, Some(self.text))?;
        if let Some(union) = tagged_union_for_narrowing(&source)
            && let Some(case) = union.cases().iter().find(|case| case.name() == name)
        {
            return Ok(NarrowTarget::Case {
                name: String::from(name),
                payload: Box::new(DataType::Struct(case.payload().clone())),
            });
        }
        let Some(target) = self.signature.type_named(name) else {
            return Err(Diagnostic {
                kind: DiagnosticKind::General,
                message: format!("`{name}` names neither a logical type nor a case of {source}"),
                range,
            });
        };
        if let Err(error) = target.ty().check_bounds() {
            return Err(Diagnostic {
                kind: DiagnosticKind::General,
                message: format!("`{name}` resolves to an invalid logical type: {error}"),
                range,
            });
        }
        Ok(NarrowTarget::Type(Box::new(target)))
    }

    fn primary(&mut self) -> Result<Expr, Diagnostic> {
        let Some(token) = self.bump().cloned() else {
            return Err(self.fail("expected an expression"));
        };
        match token.tok {
            Tok::Int(value) => Ok(Expr::Literal(Value::Int(value))),
            Tok::Uint(value) => Ok(Expr::Literal(Value::Uint(value))),
            Tok::IntegerOverflow => Err(Diagnostic {
                kind: DiagnosticKind::General,
                message: String::from(if self.text[token.range.clone()].ends_with('u') {
                    "uint literal out of range"
                } else {
                    "int literal out of range"
                }),
                range: token.range,
            }),
            Tok::Double(value) => Ok(Expr::Literal(Value::Double(value))),
            Tok::ResolvedNumber(expr) => Ok(*expr),
            Tok::Str(value) => Ok(Expr::Literal(Value::String(value))),
            Tok::True => Ok(Expr::Literal(Value::Bool(true))),
            Tok::False => Ok(Expr::Literal(Value::Bool(false))),
            Tok::Null => Ok(Expr::Literal(Value::Null)),
            Tok::LParen => self.grouped(),
            Tok::LBrack => self.list(),
            Tok::LBrace => self.map(),
            Tok::Ident(word) => self.name_or_call(word, token.range),
            _ => Err(Diagnostic {
                kind: DiagnosticKind::General,
                message: String::from("expected an expression"),
                range: token.range,
            }),
        }
    }

    // Keep the recursive grouping route small. In an unoptimized build Rust
    // reserves one frame large enough for every local in a function. Putting
    // map/call builders in `primary` therefore made a parenthesis tower pay
    // for temporaries belonging to branches it never entered, defeating the
    // explicit nesting guard before that guard could report the error.
    fn grouped(&mut self) -> Result<Expr, Diagnostic> {
        let expr = self.ternary()?;
        self.expect(&Tok::RParen, "`)`")?;
        Ok(expr)
    }

    fn list(&mut self) -> Result<Expr, Diagnostic> {
        let mut items = Vec::new();
        while self.peek() != Some(&Tok::RBrack) {
            items.push(self.ternary()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RBrack, "`]`")?;
        Ok(Expr::List(items))
    }

    fn map(&mut self) -> Result<Expr, Diagnostic> {
        let mut entries: Vec<(String, Expr)> = Vec::new();
        if self.eat(&Tok::Colon) {
            self.expect(&Tok::RBrace, "`}`")?;
            return Ok(Expr::MapLit(entries));
        }
        while self.peek() != Some(&Tok::RBrace) {
            let (key, range) = match self.bump().cloned() {
                Some(Spanned {
                    tok: Tok::Str(key),
                    range,
                    ..
                }) => (key, range),
                _ => return Err(self.fail("map keys are string literals in this subset")),
            };
            if entries.iter().any(|(existing, _)| existing == &key) {
                // Stable message prefix: callers key on
                // "duplicate map key" to assign E-DUP-KEY.
                return Err(Diagnostic {
                    kind: DiagnosticKind::DuplicateMapKey,
                    message: format!("duplicate map key `{key}`"),
                    range,
                });
            }
            self.expect(&Tok::Colon, "`:`")?;
            entries.push((key, self.ternary()?));
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RBrace, "`}`")?;
        // Maps are semantically unordered: ONE canonical form serves
        // hashing, planning, and evaluation alike.
        crate::sort::by(&mut entries, |a, b| a.0.cmp(&b.0));
        Ok(Expr::MapLit(entries))
    }

    fn name_or_call(&mut self, word: &'a str, range: Range<usize>) -> Result<Expr, Diagnostic> {
        if self.peek() != Some(&Tok::LParen) {
            if word == "now" {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: String::from("`now` is a function; write `now()`"),
                    range,
                });
            }
            return Ok(Expr::Path(vec![String::from(word)]));
        }
        self.pos += 1;
        let function = Self::registered_call(word, range.clone())?;
        let args = self.call_arguments()?;
        Self::finish_call(function, args, range)
    }

    // Keep frames on the recursive argument path small. Function lookup and
    // selector lowering do not need to stay on the stack while an argument parses.
    fn registered_call(word: &str, range: Range<usize>) -> Result<Option<Function>, Diagnostic> {
        if word == "now" {
            return Ok(None);
        }
        Ok(Some(match word {
            "asset" => Function::Asset,
            "duration" => Function::Duration,
            "timestamp" => Function::Timestamp,
            "size" => Function::Size,
            "decimal" => Function::Decimal,
            "has" => Function::Has,
            "string" => Function::String,
            "env" => {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: String::from(
                        "`env()` is admitted only for a declared environment-compatible Connector setting (in M1: `HttpClient.url`)",
                    ),
                    range,
                });
            }
            "secret" => {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: String::from(
                        "`secret()` is admitted only for a declared secret-compatible Connector setting (in M1: `HttpClient.auth_bearer`)",
                    ),
                    range,
                });
            }
            other if UNSUPPORTED_FUNCTIONS.contains(&other) => {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: format!("the `{other}` macro is outside this build's subset"),
                    range,
                });
            }
            other => {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: format!("unknown function `{other}`"),
                    range,
                });
            }
        }))
    }

    fn call_arguments(&mut self) -> Result<Vec<Expr>, Diagnostic> {
        let mut args = Vec::new();
        while self.peek() != Some(&Tok::RParen) {
            args.push(self.ternary()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen, "`)`")?;
        Ok(args)
    }

    fn finish_call(
        function: Option<Function>,
        mut args: Vec<Expr>,
        range: Range<usize>,
    ) -> Result<Expr, Diagnostic> {
        let Some(function) = function else {
            if !args.is_empty() {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: String::from("`now()` takes no arguments"),
                    range,
                });
            }
            // Context functions are bindings: the host signature remains the
            // authority for where time exists, without an evaluator opcode.
            return Ok(Expr::Path(vec![String::from("now")]));
        };
        if function == Function::Has {
            let [Expr::Path(path)] = args.as_slice() else {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: String::from(
                        "`has` requires one dotted member selector: has(object.member)",
                    ),
                    range,
                });
            };
            if path.len() < 2 {
                return Err(Diagnostic {
                    kind: DiagnosticKind::General,
                    message: String::from(
                        "`has` requires one dotted member selector: has(object.member)",
                    ),
                    range,
                });
            }
            args = vec![
                Expr::Path(path[..path.len() - 1].to_vec()),
                Expr::Literal(Value::String(path[path.len() - 1].clone())),
            ];
        }
        Ok(Expr::Call { function, args })
    }
}

/// The depth of an expression tree, counting its root as one level.
///
/// This iterative walk also counts resolved conversions before later recursive
/// passes. Containment inside literal values and types has separate bounds.
#[must_use]
pub fn structural_depth(root: &Expr) -> usize {
    measure_depth(root, |_| {})
}

fn measure_depth<'a>(root: &'a Expr, mut visit: impl FnMut(&'a Expr)) -> usize {
    let mut max = 0;
    let mut stack = vec![(root, 1usize)];
    while let Some((expr, depth)) = stack.pop() {
        max = max.max(depth);
        visit(expr);
        match expr {
            Expr::Literal(_) | Expr::Path(_) | Expr::Asset(_) => {}
            Expr::Unary { expr, .. }
            | Expr::Is { expr, .. }
            | Expr::As { expr, .. }
            | Expr::TryAs { expr, .. } => {
                stack.push((expr, depth + 1));
            }
            Expr::Binary { left, right, .. } => {
                stack.push((left, depth + 1));
                stack.push((right, depth + 1));
            }
            Expr::Ternary {
                cond,
                then,
                otherwise,
            } => {
                stack.push((cond, depth + 1));
                stack.push((then, depth + 1));
                stack.push((otherwise, depth + 1));
            }
            Expr::Index { base, index } => {
                stack.push((base, depth + 1));
                stack.push((index, depth + 1));
            }
            Expr::Call { args, .. } => {
                for arg in args {
                    stack.push((arg, depth + 1));
                }
            }
            Expr::List(items) => {
                for item in items {
                    stack.push((item, depth + 1));
                }
            }
            Expr::MapLit(pairs) => {
                for (_, value) in pairs {
                    stack.push((value, depth + 1));
                }
            }
            Expr::Struct(fields) | Expr::Tagged { fields, .. } => {
                for (_, value) in fields {
                    stack.push((value, depth + 1));
                }
            }
        }
    }
    max
}

/// Consumes a refused tree with an explicit stack — a hostile-depth
/// chain must not recurse through its own destruction. Moving the
/// children out leaves each node a leaf, so its ordinary drop is
/// flat.
fn dismantle(root: Expr) {
    let mut stack = vec![root];
    while let Some(expr) = stack.pop() {
        match expr {
            Expr::Literal(_) | Expr::Path(_) | Expr::Asset(_) => {}
            Expr::Unary { expr, .. }
            | Expr::Is { expr, .. }
            | Expr::As { expr, .. }
            | Expr::TryAs { expr, .. } => {
                stack.push(*expr);
            }
            Expr::Binary { left, right, .. } => {
                stack.push(*left);
                stack.push(*right);
            }
            Expr::Ternary {
                cond,
                then,
                otherwise,
            } => {
                stack.push(*cond);
                stack.push(*then);
                stack.push(*otherwise);
            }
            Expr::Index { base, index } => {
                stack.push(*base);
                stack.push(*index);
            }
            Expr::Call { args, .. } => stack.extend(args),
            Expr::List(items) => stack.extend(items),
            Expr::MapLit(pairs) => stack.extend(pairs.into_iter().map(|(_, value)| value)),
            Expr::Struct(fields) | Expr::Tagged { fields, .. } => {
                stack.extend(fields.into_iter().map(|(_, value)| value));
            }
        }
    }
}

fn binary(op: BinaryOp, left: Expr, right: Expr) -> Expr {
    Expr::Binary {
        op,
        number_types: None,
        left: Box::new(left),
        right: Box::new(right),
    }
}

/// Comparisons only need the value's integer carrier. A conditional also
/// exports its width: a small signed literal otherwise re-derives as `int`
/// when a `long` branch is decoded. The existing typed node records it.
fn integer_arm(value: Expr, ty: Option<&DataType>, signature: &Signature) -> Expr {
    if let Some(ty @ DataType::Integer(_)) = ty
        && check(&value, signature, None).ok().as_ref() != Some(ty)
    {
        Expr::As {
            expr: Box::new(value),
            target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(ty.clone())))),
        }
    } else {
        value
    }
}

// ===== type checking =====

// `None` checks a resolved tree, including compiler-generated closed-field
// projections. Source expressions keep their narrower indexing surface.
// Keep diagnostic-only values out of the recursive type-checking frame.
// A valid expression at the depth limit does not need this formatting state.
fn member_access_refusal(
    current: &DataType,
    receiver: &[String],
    member: &str,
    path: &str,
    signature: &Signature,
) -> String {
    match current {
        DataType::StructuralUnion(union) if union.branches().contains(&DataType::Null) => {
            let receiver = receiver.join(".");
            let non_null: Vec<_> = union
                .branches()
                .iter()
                .filter(|ty| **ty != DataType::Null)
                .collect();
            let named = match non_null.as_slice() {
                [ty] => signature
                    .types
                    .iter()
                    .find(|(_, target)| target.ty() == *ty)
                    .map(|(name, _)| name.as_str()),
                _ => None,
            };
            match named {
                Some(name) => format!(
                    "`{receiver}` may be absent (`{name}?`); test it with \
                     `{receiver} is {name}` before reading `{member}`, or use `.?{member}`"
                ),
                None => format!(
                    "`{receiver}` may be absent; test its non-null type with `is` \
                     before reading `{member}`, or use `.?{member}`"
                ),
            }
        }
        DataType::TaggedUnion(_) => {
            let receiver = receiver.join(".");
            format!(
                "`{receiver}` is a tagged union; test its case with `is`, \
                 or read it in a `match`, before reading `{member}`"
            )
        }
        _ => format!("`{path}` does not resolve to a member"),
    }
}

#[derive(Clone, Copy)]
enum CheckPass<'a> {
    Source(&'a str),
    Located(&'a MembershipSource<'a>),
    Inference,
    /// Only the immediately enclosing conversion can supply a carrier.
    Package(Option<&'a DataType>),
}

struct MembershipSource<'a> {
    text: &'a str,
    ranges: &'a [(*const Expr, Range<usize>)],
}

impl<'a> CheckPass<'a> {
    fn source(self) -> Option<&'a str> {
        match self {
            Self::Source(text) => Some(text),
            Self::Located(source) => Some(source.text),
            _ => None,
        }
    }

    fn operand(self, witness: Option<&'a DataType>) -> Self {
        if let Self::Package(_) = self {
            Self::Package(witness)
        } else {
            self
        }
    }

    fn materialized(self, ty: DataType) -> Result<DataType, Diagnostic> {
        if let Self::Package(witness) = self
            && matches!(ty, DataType::StructuralUnion(_))
            && witness != Some(&ty)
        {
            return Err(Diagnostic {
                kind: DiagnosticKind::General,
                message: String::from(
                    "a resolved optional result requires its exact union carrier",
                ),
                range: 0..0,
            });
        }
        Ok(ty)
    }
}

fn check(expr: &Expr, signature: &Signature, text: Option<&str>) -> Result<DataType, Diagnostic> {
    check_node(
        expr,
        signature,
        text.map_or(CheckPass::Inference, CheckPass::Source),
    )
}

fn check_node(
    expr: &Expr,
    signature: &Signature,
    pass: CheckPass<'_>,
) -> Result<DataType, Diagnostic> {
    let text = pass.source();
    let child = pass.operand(None);
    let whole = 0..text.map_or(0, str::len);
    let fail = |message: String| Diagnostic {
        kind: DiagnosticKind::General,
        message,
        range: whole.clone(),
    };
    match expr {
        Expr::Literal(value) => Ok(literal_type(value)),
        // Compiler-constructed only — expression source never spells one.
        Expr::Asset(_) => Ok(DataType::BYTES),
        Expr::Path(segments) => check_path(segments, signature, whole),
        Expr::Unary { op, expr } => {
            let inner = check_node(expr, signature, child)?;
            if *op == UnaryOp::Neg
                && let Expr::Literal(Value::Int(value)) = expr.as_ref()
                && let Some(negated) = value.checked_neg()
            {
                return Ok(literal_type(&Value::Int(negated)));
            }
            match (op, &inner) {
                (_, DataType::Variant) => Ok(DataType::Variant),
                (UnaryOp::Not, DataType::Bool) => Ok(DataType::Bool),
                (UnaryOp::Neg, ty)
                    if matches!(ty, DataType::Integer(IntegerType::Signed(_)))
                        || matches!(ty, DataType::Float(_))
                        || ty == &DataType::DURATION =>
                {
                    Ok(inner)
                }
                _ => Err(fail(format!("`{op}` does not accept {inner}"))),
            }
        }
        Expr::Binary {
            op,
            left,
            right,
            number_types,
        } => {
            let lhs = check_node(left, signature, child)?;
            let narrowed;
            let rhs_signature = if *op == BinaryOp::And {
                narrowed = signature.narrowed_by(left);
                &narrowed
            } else {
                signature
            };
            let rhs = check_node(right, rhs_signature, child)?;
            let qualified = needs_operand_types(*op, &lhs, &rhs);
            if number_types
                .as_deref()
                .is_some_and(|(l, r)| !qualified || *l != lhs || *r != rhs)
                || (matches!(pass, CheckPass::Package(_)) && qualified && number_types.is_none())
            {
                return Err(fail(String::from(
                    "the binary operand types do not match their expressions",
                )));
            }
            binary_type(*op, &lhs, &rhs).ok_or_else(|| {
                let message = format!("`{op}` does not accept {lhs} and {rhs}");
                let a = without_optional_null(&lhs);
                let b = without_optional_null(&rhs);
                let mut diagnostic = fail(if let Some(common) = a.common_numeric_type(b) {
                    format!("{message}: `{op}` is not defined on {common}")
                } else if a.is_numeric() && b.is_numeric() {
                    format!("{message}: no common type; use `as?` and handle null")
                } else {
                    message
                });
                if *op == BinaryOp::In
                    && let CheckPass::Located(source) = pass
                    && let Some((_, range)) = source
                        .ranges
                        .iter()
                        .find(|(operand, _)| core::ptr::eq(*operand, left.as_ref()))
                {
                    diagnostic.range = range.clone();
                }
                diagnostic
            })
        }
        Expr::Ternary {
            cond,
            then,
            otherwise,
        } => {
            let cond_ty = check_node(cond, signature, child)?;
            if !matches!(cond_ty, DataType::Bool | DataType::Variant) {
                return Err(fail(String::from("the condition must be a bool")));
            }
            let narrowed = signature.narrowed_by(cond);
            let then_ty = check_node(then, &narrowed, child)?;
            let else_ty = check_node(otherwise, signature, child)?;
            Ok(join_types(&then_ty, &else_ty))
        }
        Expr::Index { base, index } => {
            // The lowerer can inline a closed owner struct. Check its actual
            // fields, not an unconstrained variant or the claimed result type.
            let base_ty = match (pass, base.as_ref()) {
                (CheckPass::Package(_), Expr::Literal(value @ Value::Struct(_))) => {
                    literal_struct_type(value)
                        .ok_or_else(|| fail(String::from("invalid literal struct")))?
                }
                _ => check_node(base, signature, child)?,
            };
            let index_ty = check_node(index, signature, child)?;
            match base_ty {
                DataType::Variant => Err(fail(String::from(
                    "variant must be narrowed with `is` or `as` before indexing",
                ))),
                ty @ (DataType::Array(_) | DataType::Bytes(_)) => {
                    if matches!(index_ty, DataType::Integer(_) | DataType::Variant) {
                        if text.is_some() && !signature.diagnostic_recovery {
                            prove_lookup(expr, signature, "this index can be out of range; write `[?…]` and handle the absent case").map_err(fail)?;
                        }
                        Ok(if let DataType::Array(array) = ty {
                            array.element().clone()
                        } else {
                            DataType::BYTE
                        })
                    } else {
                        Err(fail(String::from("a list index must be an integer")))
                    }
                }
                DataType::Map(map) => {
                    if index_ty.is_assignable_to(map.key()) || index_ty == DataType::Variant {
                        if text.is_some() && !signature.diagnostic_recovery {
                            prove_lookup(expr, signature, "this key can be missing; write `[?…]` or `.?…` and handle the absent case").map_err(fail)?;
                        }
                        Ok(map.value().clone())
                    } else {
                        Err(fail(String::from("a map key must be a string")))
                    }
                }
                DataType::Struct(structure) if text.is_none() => {
                    let Expr::Literal(Value::String(name)) = index.as_ref() else {
                        return Err(fail(String::from(
                            "a resolved struct projection names one field",
                        )));
                    };
                    structure
                        .fields()
                        .iter()
                        .find(|field| field.name() == name)
                        .map(|field| field.ty().clone())
                        .ok_or_else(|| fail(format!("the struct has no declared member `{name}`")))
                }
                other => Err(fail(format!("`{other}` cannot be indexed"))),
            }
        }
        Expr::Call { function, args } => {
            let ty = check_function(function, args, signature, child)?;
            if function.materializes_nullable_result() {
                pass.materialized(ty)
            } else {
                Ok(ty)
            }
        }
        Expr::List(items) => {
            let mut element = DataType::Variant;
            for (index, item) in items.iter().enumerate() {
                let ty = check_node(item, signature, child)?;
                if index == 0 {
                    element = ty;
                } else {
                    element = join_types(&element, &ty);
                }
            }
            Ok(DataType::array(element))
        }
        Expr::MapLit(entries) => {
            let mut values = DataType::Variant;
            for (index, (_, value)) in entries.iter().enumerate() {
                let ty = check_node(value, signature, child)?;
                if index == 0 {
                    values = ty;
                } else {
                    values = join_types(&values, &ty);
                }
            }
            Ok(DataType::string_map(values))
        }
        Expr::Struct(fields) => {
            let mut typed = Vec::with_capacity(fields.len());
            for (name, value) in fields {
                typed.push(TypeField::new(
                    name.clone(),
                    check_node(value, signature, child)?,
                ));
            }
            StructType::new(typed)
                .map(DataType::Struct)
                .map_err(|error| fail(error.to_string()))
        }
        Expr::Tagged {
            union,
            case,
            fields,
        } => {
            let Some(selected) = union
                .cases()
                .iter()
                .find(|candidate| candidate.name() == case)
            else {
                return Err(fail(format!(
                    "case `{case}` does not belong to this tagged union"
                )));
            };
            if fields.len() != selected.payload().fields().len() {
                return Err(fail(format!(
                    "case `{case}` requires {} fields, found {}",
                    selected.payload().fields().len(),
                    fields.len()
                )));
            }
            for ((name, value), expected) in fields.iter().zip(selected.payload().fields()) {
                if name != expected.name() {
                    return Err(fail(format!(
                        "case `{case}` requires field `{}`, found `{name}`",
                        expected.name()
                    )));
                }
                let found = check_node(value, signature, child)?;
                if !found.is_assignable_to(expected.ty()) {
                    return Err(fail(format!(
                        "case `{case}` field `{name}` requires {}, found {found}",
                        expected.ty()
                    )));
                }
            }
            Ok(DataType::TaggedUnion((**union).clone()))
        }
        Expr::Is { expr, target } => {
            let source = check_node(expr, signature, child)?;
            if matches!(target.as_ref(), NarrowTarget::Type(t) if t.source().is_some()) {
                return Err(fail(String::from(
                    "a type test does not convert its operand",
                )));
            }
            check_narrowing_compatibility(&source, target, expr).map_err(fail)?;
            Ok(DataType::Bool)
        }
        Expr::As {
            expr: operand,
            target,
        }
        | Expr::TryAs {
            expr: operand,
            target,
        } => (|| {
            let optional = matches!(expr, Expr::TryAs { .. });
            let expr = operand;
            // The conversion reads the original carrier, not its narrowed
            // result type. Recheck that exact operand even after a guard has
            // established the fact; a transported case payload is not trusted.
            let mut operand_signature;
            let scope = if let Expr::Path(path) = expr.as_ref()
                && signature.narrowed.get(&path.join(".")) == Some(target)
            {
                operand_signature = signature.clone();
                operand_signature.narrowed.remove(&path.join("."));
                &operand_signature
            } else {
                signature
            };
            let witness = match target.as_ref() {
                NarrowTarget::Type(ty) if !optional => Some(ty.ty()),
                _ => None,
            };
            let source = check_node(expr, scope, pass.operand(witness))?;
            // Recheck the literal's key proof from the plan itself. This does
            // not narrow a map read from a path or claim a different value type.
            if let (Expr::MapLit(entries), DataType::Map(from), NarrowTarget::Type(t)) =
                (expr.as_ref(), &source, target.as_ref())
                && !optional
                && t.source().is_none()
                && let DataType::Map(to) = t.ty()
                && let DataType::BoundedString(max) = to.key()
                && from.value() == to.value()
                && entries.iter().all(|(key, _)| string_fits(key, *max))
            {
                return Ok(t.ty().clone());
            }
            if let NarrowTarget::Type(t) = target.as_ref()
                && let Some(claimed) = t.source()
                && (claimed != &source
                    || !(source.is_assignable_to(t.ty())
                        || source.is_numeric() && t.ty().is_numeric()))
            {
                return Err(fail(String::from(
                    "the conversion source does not match its operand",
                )));
            }
            check_narrowing_compatibility(&source, target, expr).map_err(fail)?;
            let result = match target.as_ref() {
                NarrowTarget::Type(target) => target.ty().clone(),
                NarrowTarget::Case { payload, .. } => (**payload).clone(),
            };
            if optional {
                return pass.materialized(nullable_result(result).map_err(fail)?);
            }
            if text.is_some()
                && !signature.diagnostic_recovery
                && !cast_is_proven(expr, target, &source, signature).map_err(fail)?
            {
                let mut diagnostic = fail(String::from(
                    "this `as` can fail; write `as? T`, or test `is T` first",
                ));
                if matches!(expr.as_ref(), Expr::Path(path) if matches!(path.as_slice(), [name] if name == "data"))
                    && let NarrowTarget::Type(ty) = target.as_ref()
                {
                    if signature
                        .input_casts
                        .as_ref()
                        .is_some_and(|types| types.contains(ty.ty()))
                    {
                        return Ok(result);
                    }
                    diagnostic.kind = DiagnosticKind::InputCast(Box::new(ty.ty().clone()));
                }
                return Err(diagnostic);
            }
            Ok(result)
        })(),
    }
}

fn check_path(
    segments: &[String],
    signature: &Signature,
    range: Range<usize>,
) -> Result<DataType, Diagnostic> {
    let fail = |message: String| Diagnostic {
        kind: DiagnosticKind::General,
        message,
        range: range.clone(),
    };

    let dotted = segments.join(".");
    let mut resolved = None;
    for length in (1..=segments.len()).rev() {
        let prefix = segments[..length].join(".");
        if let Some(ty) = signature.get(&prefix) {
            resolved = Some((ty.clone(), length));
            break;
        }
    }
    let Some((mut current, consumed)) = resolved else {
        if matches!(segments, [owner, key, ..] if owner == "instance" && key == "key") {
            return Err(Diagnostic {
                kind: DiagnosticKind::MissingInstanceKey,
                message: String::from(
                    "`instance.key` needs an owner that declares `instance = { key = … }`; a Graph passes its key to descendants through a `val`",
                ),
                range: range.clone(),
            });
        }
        return Err(fail(format!("`{}` is not a visible name", segments[0])));
    };
    if consumed < segments.len()
        && matches!(current, DataType::TaggedUnion(_))
        && let Some(DataType::TaggedUnion(union)) = signature
            .selected_cases
            .get(&segments[..consumed].join("."))
        && let [case] = union.cases()
    {
        current = DataType::Struct(case.payload().clone());
    }
    for (offset, segment) in segments[consumed..].iter().enumerate() {
        current = match current {
            // Metadata paths are checked against their own sealed
            // sys/app/ext grid after expression collection. The
            // temporary `meta: variant` binding is not a payload
            // escape hatch; ordinary dynamic data must narrow first.
            DataType::Variant if signature.is_metadata_root(&segments[..consumed].join(".")) => {
                DataType::Variant
            }
            DataType::Variant => {
                return Err(fail(format!(
                    "`{dotted}` reaches variant; narrow it with `is` or `as` before member access"
                )));
            }
            DataType::Map(map) if map.key() == &DataType::String => {
                if !range.is_empty() && !signature.diagnostic_recovery {
                    prove_lookup(
                        &Expr::Path(segments[..consumed + offset + 1].to_vec()),
                        signature,
                        "this key can be missing; write `.?…` and handle the absent case",
                    )
                    .map_err(fail)?;
                }
                map.value().clone()
            }
            DataType::Struct(structure) => structure
                .fields()
                .iter()
                .find(|field| field.name() == segment)
                .map(|field| field.ty().clone())
                .ok_or_else(|| fail(format!("`{dotted}` has no declared member `{segment}`")))?,
            ref other => {
                return Err(fail(member_access_refusal(
                    other,
                    &segments[..consumed + offset],
                    segment,
                    &dotted,
                    signature,
                )));
            }
        };
    }
    Ok(current)
}

/// Declared type of a named struct field or a string-keyed map value.
#[must_use]
pub fn member_type<'a>(receiver: &'a DataType, member: &str) -> Option<&'a DataType> {
    match receiver {
        DataType::Struct(structure) => structure
            .fields()
            .iter()
            .find(|field| field.name() == member)
            .map(TypeField::ty),
        DataType::Map(map) if map.key() == &DataType::String => Some(map.value()),
        _ => None,
    }
}

/// A nullable result flattens a nullable field. Source type declarations
/// still pass through the ordinary overlap and size checks.
pub(crate) fn nullable_result(ty: DataType) -> Result<DataType, String> {
    if matches!(ty, DataType::Null | DataType::Variant)
        || matches!(&ty, DataType::StructuralUnion(u) if u.branches().contains(&DataType::Null))
    {
        Ok(ty)
    } else {
        ty.optional().map_err(|err| err.to_string())
    }
}

fn present_type(ty: &DataType) -> Option<DataType> {
    let DataType::StructuralUnion(u) = ty else {
        return None;
    };
    if !u.branches().contains(&DataType::Null) {
        return None;
    }
    let mut present = u
        .branches()
        .iter()
        .filter(|b| **b != DataType::Null)
        .cloned()
        .peekable();
    let first = present.next()?;
    if present.peek().is_none() {
        Some(first)
    } else {
        DataType::structural_union(core::iter::once(first).chain(present).collect()).ok()
    }
}

/// Only `T | null` supplies one peer type. A wider union does not.
fn without_optional_null(ty: &DataType) -> &DataType {
    if let DataType::StructuralUnion(union) = ty
        && let [DataType::Null, inner] | [inner, DataType::Null] = union.branches()
    {
        inner
    } else {
        ty
    }
}

fn metadata_zone(expr: &Expr, signature: &Signature) -> bool {
    let Expr::Path(segments) = expr else {
        return false;
    };
    let Some((zone, prefix)) = segments.split_last() else {
        return false;
    };
    matches!(zone.as_str(), "app" | "ext" | "sys") && signature.is_metadata_root(&prefix.join("."))
}

fn metadata_leaf_type(path: &[String], sig: &Signature) -> Option<DataType> {
    let zone = (1..path.len()).find(|n| sig.is_metadata_root(&path[..*n].join(".")))?;
    let key = path.get(zone + 1..)?.join(".");
    match path.get(zone)?.as_str() {
        "app" => sig.app_leaf_types.as_deref()?.get(&key).cloned(),
        "ext" => crate::plan::standard_ext_field_type(&key),
        "sys" => match key.as_str() {
            "id" | "origin_id" => Some(DataType::String),
            "graph_version" => Some(DataType::INT),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn optional_call_type(
    function: &Function,
    base: &DataType,
    argument: &DataType,
    key: &Expr,
) -> Result<DataType, String> {
    let present = present_type(base);
    if *function == Function::OrValue {
        let ty =
            present.ok_or_else(|| String::from("`.orValue()` needs a value that may be absent"))?;
        return if argument.is_assignable_to(&ty) {
            Ok(ty)
        } else if let Some(common) = ty.common_numeric_type(argument) {
            Ok(common)
        } else {
            Err(format!("the default must fit {ty}, not {argument}"))
        };
    }
    let ty = present.as_ref().unwrap_or(base);
    let result = match (function, ty, key) {
        (
            Function::OptionalMember,
            DataType::Map(_) | DataType::Struct(_),
            Expr::Literal(Value::String(name)),
        ) if present.is_some() || matches!(ty, DataType::Map(_)) => member_type(ty, name)
            .cloned()
            .ok_or_else(|| format!("`{ty}` has no declared member `{name}`"))?,
        (Function::OptionalIndex, DataType::Array(array), _)
            if matches!(argument, DataType::Integer(_)) =>
        {
            array.element().clone()
        }
        (Function::OptionalIndex, DataType::Bytes(_), _)
            if matches!(argument, DataType::Integer(_)) =>
        {
            DataType::BYTE
        }
        (Function::OptionalIndex, DataType::Map(map), _)
            if argument.is_assignable_to(map.key()) =>
        {
            map.value().clone()
        }
        _ => {
            return Err(format!(
                "`{function}` needs a nullable struct or a collection with a compatible key, not {base} and {argument}"
            ));
        }
    };
    nullable_result(result)
}

fn is_plan_constant(root: &Expr, constants: &BTreeMap<String, EvalValue>) -> bool {
    let mut closed = true;
    let depth = measure_depth(root, |node| match node {
        Expr::Path(path) => {
            closed &= constants.contains_key(&path.join("."))
                || path
                    .first()
                    .is_some_and(|name| constants.contains_key(name))
        }
        Expr::Asset(_) => closed = false,
        _ => {}
    });
    closed && depth <= MAX_EXPRESSION_DEPTH
}

fn plan_constant(root: &Expr, signature: &Signature) -> Option<Result<EvalValue, Error>> {
    let empty = BTreeMap::new();
    let constants = signature.constants.as_deref().unwrap_or(&empty);
    is_plan_constant(root, constants).then(|| eval_expr(root, constants))
}

fn prove_lookup(root: &Expr, signature: &Signature, absent: &str) -> Result<(), String> {
    match plan_constant(root, signature) {
        Some(Ok(_)) => Ok(()),
        Some(Err(error)) => Err(error.message),
        None => Err(String::from(absent)),
    }
}

fn cast_is_proven(
    operand: &Expr,
    target: &NarrowTarget,
    source: &DataType,
    sig: &Signature,
) -> Result<bool, String> {
    if let Expr::Path(path) = operand {
        let name = path.join(".");
        if sig
            .narrowed
            .get(&name)
            .is_some_and(|known| **known == *target)
        {
            return Ok(true);
        }
        if let NarrowTarget::Type(ty) = target
            && metadata_leaf_type(path, sig).is_some_and(|leaf| leaf.is_assignable_to(ty.ty()))
        {
            return Ok(true);
        }
        if let (Some(DataType::TaggedUnion(selected)), NarrowTarget::Case { name, .. }) =
            (sig.selected_cases.get(&name), target)
            && matches!(selected.cases(), [case] if case.name() == name)
        {
            return Ok(true);
        }
    }
    if let NarrowTarget::Type(ty) = target
        && (source.is_assignable_to(ty.ty()) || *ty.ty() == DataType::Variant)
    {
        return Ok(true);
    }
    let Some(value) = plan_constant(operand, sig) else {
        return Ok(false);
    };
    let value = value
        .and_then(EvalValue::into_value)
        .map_err(|err| err.message)?;
    narrow_value(value, target, false)
        .map(|_| true)
        .map_err(|err| err.to_string())
}

fn check_function(
    function: &Function,
    args: &[Expr],
    signature: &Signature,
    child: CheckPass<'_>,
) -> Result<DataType, Diagnostic> {
    let text = child.source();
    let whole = 0..text.map_or(0, str::len);
    let fail = |message| Diagnostic {
        kind: DiagnosticKind::General,
        message,
        range: whole.clone(),
    };
    match function {
        Function::OptionalMember | Function::OptionalIndex | Function::OrValue => (|| {
            let [base, arg] = args else {
                return Err(fail(format!(
                    "`{function}` requires a receiver and one argument"
                )));
            };
            let base_type = check_node(base, signature, child)?;
            let arg_type = check_node(arg, signature, child)?;
            if *function == Function::OptionalMember
                && metadata_zone(base, signature)
                && let Expr::Literal(Value::String(name)) = arg
            {
                // The host seals the metadata grid after collecting writes.
                let Expr::Path(mut path) = base.clone() else {
                    return Err(fail(String::from("expected a metadata zone")));
                };
                path.push(name.clone());
                return signature
                    .get(&path.join("."))
                    .cloned()
                    .or_else(|| metadata_leaf_type(&path, signature))
                    .map_or(Ok(DataType::Variant), |ty| {
                        nullable_result(ty).map_err(fail)
                    });
            }
            optional_call_type(function, &base_type, &arg_type, arg).map_err(fail)
        })(),
        Function::Contains | Function::StartsWith | Function::EndsWith => {
            if args.len() != 2 {
                return Err(fail(format!("`.{function}()` takes one string argument")));
            }
            args.iter().try_for_each(|arg| {
                if check_node(arg, signature, child)?.is_assignable_to(&DataType::String) {
                    Ok(())
                } else {
                    Err(fail(format!(
                        "`.{function}()` requires a string receiver and argument"
                    )))
                }
            })?;
            Ok(DataType::Bool)
        }
        Function::Member => {
            let [receiver, Expr::Literal(Value::String(member))] = args else {
                return Err(fail(String::from(
                    "a field selection needs one receiver and a member name",
                )));
            };
            let ty = check_node(receiver, signature, child)?;
            if text.is_some() && !signature.diagnostic_recovery && matches!(ty, DataType::Map(_)) {
                prove_lookup(
                    &Expr::Call {
                        function: Function::Member,
                        args: args.to_vec(),
                    },
                    signature,
                    "this key can be missing; write `.?…` and handle the absent case",
                )
                .map_err(fail)?;
            }
            member_type(&ty, member)
                .cloned()
                .ok_or_else(|| fail(format!("`{ty}` has no declared member `{member}`")))
        }
        Function::Has => {
            let [receiver, Expr::Literal(Value::String(_))] = args else {
                return Err(fail(String::from(
                    "`has` requires an object and a literal member name",
                )));
            };
            match check_node(receiver, signature, child)? {
                DataType::Map(map) if map.key() == &DataType::String => Ok(DataType::Bool),
                DataType::Struct(_) => Ok(DataType::Bool),
                _ => Err(fail(String::from(
                    "`has` requires a resolved object; narrow variant to a string-keyed map or struct first",
                ))),
            }
        }
        Function::Asset => {
            if !(1..=2).contains(&args.len()) {
                return Err(Diagnostic {
                    kind: DiagnosticKind::AssetCall,
                    message: String::from("`asset` takes a path and an optional content type"),
                    range: whole.clone(),
                });
            }
            for arg in args {
                if !check_node(arg, signature, child)?.is_assignable_to(&DataType::String) {
                    return Err(Diagnostic {
                        kind: DiagnosticKind::AssetCall,
                        message: String::from("`asset` arguments must be strings"),
                        range: whole.clone(),
                    });
                }
            }
            Ok(DataType::BYTES)
        }
        Function::Duration | Function::Timestamp | Function::Decimal => (|| {
            if args.len() != 1 {
                return Err(fail(String::from("this function takes one argument")));
            }
            let arg = check_node(&args[0], signature, child)?;
            if !matches!(
                arg,
                DataType::String | DataType::BoundedString(_) | DataType::Variant
            ) {
                return Err(fail(String::from("the argument must be a string")));
            }
            let result = match function {
                Function::Duration => DataType::DURATION,
                Function::Decimal => DataType::Number,
                _ => DataType::TIMESTAMP,
            };
            let empty = BTreeMap::new();
            let bindings = signature.constants.as_deref().unwrap_or(&empty);
            if is_plan_constant(&args[0], bindings) {
                if text.is_none() && !signature.diagnostic_recovery {
                    let value = eval_expr(&args[0], bindings).map_err(|e| fail(e.message))?;
                    apply_function(function, args, &[value]).map_err(|e| fail(e.message))?;
                }
                Ok(result)
            } else {
                nullable_result(result).map_err(fail)
            }
        })(),
        Function::String => {
            // A string rendered as a string retains its type. Check the
            // innermost operand once, without stacking one frame per render.
            let mut args = args;
            while let [
                Expr::Call {
                    function: Function::String,
                    args: inner,
                },
            ] = args
            {
                args = inner;
            }
            let [arg] = args else {
                return Err(fail(String::from("`string` takes one argument")));
            };
            let ty = if text.is_none() {
                let marker = float_width_operand(arg);
                let ty = check_node(marker.map_or(arg, |(operand, _)| operand), signature, child)?;
                if marker.map(|(_, width)| DataType::Float(width))
                    != matches!(ty, DataType::HALF | DataType::FLOAT).then_some(ty.clone())
                {
                    return Err(fail(String::from(
                        "a floating render must carry the width of its operand",
                    )));
                }
                ty
            } else {
                check_node(arg, signature, child)?
            };
            use crate::datatype::{TemporalType, TimeZone};
            match ty {
                DataType::String
                | DataType::BoundedString(_)
                | DataType::Bool
                | DataType::Integer(_)
                | DataType::Decimal(_)
                | DataType::Number
                | DataType::Float(_)
                | DataType::Enum(_)
                | DataType::Temporal(
                    TemporalType::Duration(_)
                    | TemporalType::Timestamp {
                        zone: TimeZone::Utc,
                        ..
                    },
                ) => Ok(DataType::String),
                DataType::Variant => Err(fail(String::from(
                    "`string()` does not accept variant; narrow it with `is` or `as` first",
                ))),
                DataType::StructuralUnion(ref u) if u.branches().contains(&DataType::Null) => {
                    Err(fail(String::from(
                        "`string()` does not accept a value that may be absent; test it first",
                    )))
                }
                _ => Err(fail(format!("`string()` does not accept {ty}"))),
            }
        }
        Function::Size => {
            if args.len() != 1 {
                return Err(fail(String::from("`size` takes one argument")));
            }
            let arg = check_node(&args[0], signature, child)?;
            match arg {
                DataType::String
                | DataType::BoundedString(_)
                | DataType::Bytes(_)
                | DataType::Array(_)
                | DataType::Map(_)
                | DataType::Variant => Ok(DataType::INT),
                other => Err(fail(format!("`size` does not accept `{other}`"))),
            }
        }
    }
}

fn render_scalar(value: &EvalValue, width: crate::datatype::FloatType) -> Result<EvalValue, Error> {
    use crate::datatype::numeric;
    let text = match value {
        EvalValue::String(s) | EvalValue::Enum(s) => s.clone(),
        EvalValue::Bool(b) => b.to_string(),
        EvalValue::Int(n) => n.to_string(),
        EvalValue::Uint(n) => n.to_string(),
        EvalValue::Double(n) => numeric::display_float(*n, width),
        EvalValue::Decimal { unscaled, scale } if *scale < 0 => {
            format!("{unscaled}e{}", scale.unsigned_abs())
        }
        EvalValue::Decimal { unscaled, scale } => {
            let mut s = String::new();
            crate::json::write_decimal(*unscaled, *scale, &mut s)
                .map_err(|err| fault(err.message))?;
            s
        }
        EvalValue::Duration(n) => crate::time::Duration::from_nanoseconds(*n).to_string(),
        EvalValue::Timestamp(t) => t.to_utc_string().ok_or_else(|| {
            fault(String::from(
                "a UTC timestamp outside years 0001 through 9999 has no string spelling",
            ))
        })?,
        other => {
            return Err(fault(format!(
                "`string()` does not accept {}",
                other.kind_name()
            )));
        }
    };
    Ok(EvalValue::String(text))
}

fn float_width_operand(arg: &Expr) -> Option<(&Expr, crate::datatype::FloatType)> {
    if let Expr::As { expr, target } = arg
        && let NarrowTarget::Type(ty) = target.as_ref()
        && let DataType::Float(width) = ty.ty()
        && width.bits() < 64
    {
        return Some((expr, *width));
    }
    None
}

/// Re-derives the result type of an already parsed expression against an
/// explicit immutable environment. Transport validation uses this rather
/// than trusting [`Tree::ty`]; diagnostics remain the source compiler's job.
pub(crate) fn rederive_type(expr: &Expr, signature: &Signature) -> Option<DataType> {
    check_node(expr, signature, CheckPass::Package(None)).ok()
}

// A case name belongs to a tagged union, including its nullable form. Do not
// choose a union by name from several unrelated structural branches.
pub(crate) fn tagged_union_for_narrowing(source: &DataType) -> Option<&TaggedUnionType> {
    match source {
        DataType::TaggedUnion(union) => Some(union),
        DataType::StructuralUnion(union) => match union.branches() {
            [DataType::Null, DataType::TaggedUnion(union)]
            | [DataType::TaggedUnion(union), DataType::Null] => Some(union),
            _ => None,
        },
        _ => None,
    }
}

fn check_narrowing_compatibility(
    source: &DataType,
    target: &NarrowTarget,
    operand: &Expr,
) -> Result<(), String> {
    // A known empty map has no key witness. Do not extend this constructor
    // rule to a path or a nonempty map whose keys have a different type.
    if matches!(target, NarrowTarget::Type(ty) if matches!(ty.ty(), DataType::Map(_)))
        && match operand {
            Expr::MapLit(entries) => entries.is_empty(),
            Expr::Literal(Value::Map(entries)) => entries.is_empty(),
            Expr::Literal(Value::KeyedMap(entries)) => entries.is_empty(),
            _ => false,
        }
    {
        return Ok(());
    }
    match target {
        NarrowTarget::Case { name, payload } => match tagged_union_for_narrowing(source) {
            Some(union)
                if union.cases().iter().any(|case| {
                    case.name() == name
                        && matches!(payload.as_ref(), DataType::Struct(structure)
                            if structure == case.payload())
                }) =>
            {
                Ok(())
            }
            _ => Err(format!(
                "case `{name}` and its payload do not belong to the operand type {source}"
            )),
        },
        NarrowTarget::Type(target) => {
            if target.source().is_some() && source.is_numeric() && target.ty().is_numeric() {
                return Ok(());
            }
            let target = target.ty();
            if matches!(source, DataType::Variant)
                || matches!(target, DataType::Variant)
                || source.is_assignable_to(target)
                || target.is_assignable_to(source)
                || matches!(
                    (source, target),
                    (DataType::Integer(_), DataType::Decimal(_))
                )
                || matches!(
                    source,
                    DataType::StructuralUnion(_) | DataType::TaggedUnion(_)
                )
                || matches!(
                    target,
                    DataType::StructuralUnion(_) | DataType::TaggedUnion(_)
                )
            {
                Ok(())
            } else {
                Err(format!("a {source} cannot be narrowed to {target}"))
            }
        }
    }
}

/// The closed shape a package reader can recover from a materialized
/// struct alone. A declared width, enum or collection schema not witnessed
/// by the literals must come from the owner binding instead.
#[must_use]
pub fn literal_struct_type(value: &Value) -> Option<DataType> {
    use crate::datatype::{MAX_TYPE_MEMBERS, MAX_TYPE_NESTING, MAX_TYPE_NODES};
    fn shape(value: &Value, depth: usize, left: &mut usize) -> Option<DataType> {
        *left = left.checked_sub(1)?;
        if depth > MAX_TYPE_NESTING {
            return None;
        }
        let Value::Struct(fields) = value else {
            return Some(literal_type(value));
        };
        if fields.len() > MAX_TYPE_MEMBERS || fields.len() > *left {
            return None;
        }
        let mut typed = Vec::with_capacity(fields.len());
        for (name, value) in fields {
            typed.push(TypeField::new(name.clone(), shape(value, depth + 1, left)?));
        }
        StructType::new(typed).ok().map(DataType::Struct)
    }
    if !matches!(value, Value::Struct(_)) {
        return None;
    }
    let mut left = MAX_TYPE_NODES;
    shape(value, 1, &mut left).filter(|ty| ty.check_bounds().is_ok())
}

/// The type a bare literal supplies to an expression without a declaration.
/// A materialized value alone does not retain a wider binding type such as `decimal`.
#[must_use]
pub fn literal_type(value: &Value) -> DataType {
    match value {
        Value::Bool(_) => DataType::Bool,
        Value::Int(value) => {
            if i32::try_from(*value).is_ok() {
                DataType::INT
            } else {
                DataType::LONG
            }
        }
        Value::Uint(value) => DataType::unsigned_literal(*value),
        Value::Double(_) => DataType::DOUBLE,
        Value::String(_) => DataType::String,
        Value::Bytes(_) => DataType::BYTES,
        Value::Duration(_) => DataType::DURATION,
        Value::Timestamp(_) => DataType::TIMESTAMP,
        Value::Null => DataType::Null,
        Value::Array(_) => DataType::array(DataType::Variant),
        Value::Map(_) => DataType::string_map(DataType::Variant),
        Value::KeyedMap(_) => DataType::Variant,
        // No struct type exists in the annotation subset; the value
        // carries its own witness and types as dynamic.
        Value::Struct(_) => DataType::Variant,
        Value::Decimal { .. } => DataType::Number,
        Value::Uuid(_) => DataType::Uuid,
        Value::Date(_)
        | Value::Time(_)
        | Value::TimestampNtz(_)
        | Value::Interval { .. }
        | Value::Enum(_)
        | Value::StructuralUnion { .. }
        | Value::TaggedUnion(_) => DataType::Variant,
    }
}

fn widen_operand(root: &mut Expr, source: &DataType, target: &DataType) {
    if source.changes_carrier_to(target) && source.is_assignable_to(target) {
        let inner = core::mem::replace(root, Expr::Literal(Value::Null));
        *root = Expr::As {
            expr: Box::new(inner),
            target: Box::new(NarrowTarget::Type(Box::new(NarrowType::conversion(
                source.clone(),
                target.clone(),
            )))),
        };
    }
}

fn resolve_numeric_elements<'a>(
    elements: impl Iterator<Item = &'a mut Expr>,
    signature: &Signature,
) {
    let mut common = None;
    let mut typed = Vec::new();
    for element in elements {
        resolve_narrowed_reads(element, signature);
        if let Ok(ty) = check(element, signature, None) {
            common = Some(
                common
                    .as_ref()
                    .map_or_else(|| ty.clone(), |a| join_types(a, &ty)),
            );
            typed.push((element, ty));
        }
    }
    if let Some(common) = common {
        for (element, ty) in typed {
            widen_operand(element, &ty, &common);
        }
    }
}

fn join_types(left: &DataType, right: &DataType) -> DataType {
    if left == right {
        left.clone()
    } else {
        left.common_numeric_type(right).unwrap_or(DataType::Variant)
    }
}

/// A source list of bytes constructs compact data. The type witness belongs
/// to the list expression, never to a JSON array or an arbitrary variant.
#[must_use]
pub fn byte_array_literal(items: Vec<Expr>, length: crate::datatype::BinaryType) -> Expr {
    Expr::As {
        expr: Box::new(Expr::List(items)),
        target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(
            DataType::Bytes(length),
        )))),
    }
}

fn needs_operand_types(op: BinaryOp, lhs: &DataType, rhs: &DataType) -> bool {
    match op {
        BinaryOp::Eq | BinaryOp::Ne => equality::needs_types(lhs, rhs),
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
            matches!((lhs, rhs), (DataType::Float(_), DataType::Float(_)))
                && matches!(numeric(lhs, rhs), Some(DataType::HALF | DataType::FLOAT))
        }
        _ => false,
    }
}

fn membership_member(container: &DataType) -> Option<&DataType> {
    match container {
        DataType::Array(array) => Some(array.element()),
        DataType::Bytes(_) => Some(&DataType::BYTE),
        DataType::Map(map) => Some(map.key()),
        _ => None,
    }
}

fn binary_type(op: BinaryOp, lhs: &DataType, rhs: &DataType) -> Option<DataType> {
    use BinaryOp::{Add, And, Div, Eq, Ge, Gt, Le, Lt, Mul, Ne, Or, Rem, Sub};
    if op == BinaryOp::In {
        return (rhs == &DataType::Variant
            || membership_member(rhs)
                .is_some_and(|member| lhs == &DataType::Variant || lhs.is_assignable_to(member)))
        .then_some(DataType::Bool);
    }
    if matches!(lhs, DataType::Variant) || matches!(rhs, DataType::Variant) {
        return match op {
            Eq | Ne | Lt | Le | Gt | Ge | And | Or => Some(DataType::Bool),
            _ => Some(DataType::Variant),
        };
    }
    match op {
        BinaryOp::In => unreachable!("handled above"),
        And | Or => (lhs == &DataType::Bool && rhs == &DataType::Bool).then_some(DataType::Bool),
        Eq | Ne => equality_compatible(lhs, rhs).then_some(DataType::Bool),
        Lt | Le | Gt | Ge => {
            let comparable = numeric(lhs, rhs).is_some()
                || (lhs.is_assignable_to(&DataType::String)
                    && rhs.is_assignable_to(&DataType::String))
                || (lhs == rhs && (lhs == &DataType::DURATION || lhs == &DataType::TIMESTAMP));
            comparable.then_some(DataType::Bool)
        }
        Add if lhs.is_assignable_to(&DataType::String)
            && rhs.is_assignable_to(&DataType::String) =>
        {
            Some(DataType::String)
        }
        Add if lhs == &DataType::DURATION && rhs == &DataType::DURATION => Some(DataType::DURATION),
        Add if (lhs == &DataType::TIMESTAMP && rhs == &DataType::DURATION)
            || (lhs == &DataType::DURATION && rhs == &DataType::TIMESTAMP) =>
        {
            Some(DataType::TIMESTAMP)
        }
        Sub if lhs == &DataType::DURATION && rhs == &DataType::DURATION => Some(DataType::DURATION),
        Sub if lhs == &DataType::TIMESTAMP && rhs == &DataType::DURATION => {
            Some(DataType::TIMESTAMP)
        }
        Sub if lhs == &DataType::TIMESTAMP && rhs == &DataType::TIMESTAMP => {
            Some(DataType::DURATION)
        }
        Add | Sub => numeric(lhs, rhs),
        Mul | Div | Rem => numeric(lhs, rhs),
    }
}

fn equality_compatible(lhs: &DataType, rhs: &DataType) -> bool {
    let lhs = without_optional_null(lhs);
    let rhs = without_optional_null(rhs);
    // Null and nonnumeric values retain ordinary structural equality.
    !lhs.is_numeric()
        || !rhs.is_numeric()
        || lhs.common_numeric_type(rhs).is_some()
        // Equality needs the exact values, not a 39th coefficient digit
        // to rescale domains at opposite ends of decimal128.
        || matches!((lhs, rhs), (DataType::Decimal(_), DataType::Decimal(_)))
}

fn numeric(lhs: &DataType, rhs: &DataType) -> Option<DataType> {
    lhs.common_numeric_type(rhs)
        .filter(|t| matches!(t, DataType::Integer(_) | DataType::Float(_)))
}

// ===== evaluation =====

/// Upgrades a payload witness at a point of STRUCTURAL consumption;
/// every other value passes through. Carrying positions (a `val`
/// binding, a ternary result, a list element) never call this — that
/// is what keeps `val copy = data` as lazy as `data` itself.
fn concrete(value: EvalValue, bindings: &dyn Bindings) -> Result<EvalValue, Error> {
    match value {
        EvalValue::Payload(reference) => concrete(bindings.payload(&reference)?, bindings),
        // A structural-union branch is transparent once an expression
        // consumes it. Its branch index remains intact in the materialized
        // `Value` and journal; the expression sees the selected logical
        // value after the checker has proved the narrowing.
        EvalValue::StructuralUnion { value, .. } => concrete(*value, bindings),
        other => Ok(other),
    }
}

/// The deep variant for comparisons: a witness inside a composite
/// materializes too, so `[data] == [x]` compares values, never
/// markers.
fn concrete_deep(value: EvalValue, bindings: &dyn Bindings) -> Result<EvalValue, Error> {
    materialize_deep(value, bindings, false)
}

fn materialize_deep(
    value: EvalValue,
    bindings: &dyn Bindings,
    preserve_branches: bool,
) -> Result<EvalValue, Error> {
    let resolve = |value| materialize_deep(value, bindings, preserve_branches);
    Ok(match value {
        // Loaded payloads can still contain retained union branches. Apply
        // the same comparison/type-test rule as for an already bound value.
        EvalValue::Payload(reference) => resolve(bindings.payload(&reference)?)?,
        EvalValue::List(items) => {
            EvalValue::List(items.into_iter().map(resolve).collect::<Result<_, _>>()?)
        }
        EvalValue::Map(map) => {
            let mut deep = BTreeMap::new();
            for (key, value) in map {
                deep.insert(key, resolve(value)?);
            }
            EvalValue::Map(deep)
        }
        EvalValue::KeyedMap(entries) => EvalValue::KeyedMap(
            entries
                .into_iter()
                .map(|(key, value)| Ok((resolve(key)?, resolve(value)?)))
                .collect::<Result<_, Error>>()?,
        ),
        EvalValue::Struct(fields) => EvalValue::Struct(
            fields
                .into_iter()
                .map(|(name, value)| Ok((name, resolve(value)?)))
                .collect::<Result<_, _>>()?,
        ),
        // Structural branches are pairwise disjoint, so exposing the selected
        // value cannot guess between cases. Tagged unions stay tagged because
        // their case name is semantic and payload shapes may coincide.
        EvalValue::StructuralUnion { branch, value } if preserve_branches => {
            EvalValue::StructuralUnion {
                branch,
                value: Box::new(resolve(*value)?),
            }
        }
        EvalValue::StructuralUnion { value, .. } => resolve(*value)?,
        EvalValue::TaggedUnion { case, payload } => EvalValue::TaggedUnion {
            case,
            payload: payload
                .into_iter()
                .map(|(name, value)| Ok((name, resolve(value)?)))
                .collect::<Result<_, Error>>()?,
        },
        other => other,
    })
}

fn eval_expr(expr: &Expr, bindings: &dyn Bindings) -> Result<EvalValue, Error> {
    match expr {
        Expr::Literal(value) => Ok(EvalValue::from(value.clone())),
        Expr::Asset(index) => bindings.asset(*index),
        Expr::Path(segments) => {
            if segments.len() == 1 {
                return bindings
                    .get(&segments[0])?
                    .ok_or_else(|| fault(format!("`{}` is not bound", segments[0])));
            }
            let dotted = segments.join(".");
            if let Some(value) = bindings.get(&dotted)? {
                return Ok(value);
            }
            // A structured key is bound at `instance.key`, not at `instance`.
            let (root, fields) = match segments.as_slice() {
                [instance, key, tail @ ..] if instance == "instance" && key == "key" => {
                    ("instance.key", tail)
                }
                _ => (segments[0].as_str(), &segments[1..]),
            };
            let mut value = bindings
                .get(root)?
                .ok_or_else(|| fault(format!("`{root}` is not bound")))?;
            for segment in fields {
                // A member access IS the structural demand.
                value = concrete(value, bindings)?;
                match value {
                    EvalValue::KeyedMap(entries) if entries.is_empty() => {
                        return Err(fault(format!("`{dotted}` has no member `{segment}`")));
                    }
                    EvalValue::Map(mut map) => {
                        value = map.remove(segment.as_str()).ok_or_else(|| {
                            fault(format!("`{dotted}` has no member `{segment}`"))
                        })?;
                    }
                    EvalValue::Struct(fields) => {
                        value = fields
                            .into_iter()
                            .find(|(name, _)| name == segment)
                            .map(|(_, value)| value)
                            .ok_or_else(|| {
                                fault(format!("`{dotted}` has no member `{segment}`"))
                            })?;
                    }
                    EvalValue::TaggedUnion { payload, .. } => {
                        value = payload
                            .into_iter()
                            .find(|(name, _)| name == segment)
                            .map(|(_, value)| value)
                            .ok_or_else(|| {
                                fault(format!("`{dotted}` has no member `{segment}`"))
                            })?;
                    }
                    _ => return Err(fault(format!("`{dotted}` is not a map"))),
                }
            }
            Ok(value)
        }
        Expr::Unary { op, expr } => {
            let value = concrete(eval_expr(expr, bindings)?, bindings)?;
            match (op, value) {
                (UnaryOp::Not, EvalValue::Bool(b)) => Ok(EvalValue::Bool(!b)),
                (UnaryOp::Neg, EvalValue::Int(i)) => i
                    .checked_neg()
                    .map(EvalValue::Int)
                    .ok_or_else(|| fault(String::from("integer overflow"))),
                (UnaryOp::Neg, EvalValue::Double(d)) => Ok(EvalValue::Double(-d)),
                (UnaryOp::Neg, EvalValue::Duration(d)) => d
                    .checked_neg()
                    .map(EvalValue::Duration)
                    .ok_or_else(|| fault(String::from("duration overflow"))),
                (_, other) => Err(fault(format!(
                    "operator does not accept {}",
                    other.kind_name()
                ))),
            }
        }
        Expr::Binary {
            op,
            left,
            right,
            number_types,
        } => eval_binary(*op, left, right, number_types.as_deref(), bindings),
        Expr::Ternary {
            cond,
            then,
            otherwise,
        } => match concrete(eval_expr(cond, bindings)?, bindings)? {
            EvalValue::Bool(true) => eval_expr(then, bindings),
            EvalValue::Bool(false) => eval_expr(otherwise, bindings),
            other => Err(fault(format!(
                "the condition evaluated to {}",
                other.kind_name()
            ))),
        },
        Expr::Index { base, index } => eval_index(base, index, bindings, false),
        Expr::Call {
            function: Function::OptionalIndex | Function::OptionalMember,
            args,
        } => {
            let [base, key] = args.as_slice() else {
                return Err(fault(String::from("invalid optional selection")));
            };
            eval_index(base, key, bindings, true)
        }
        Expr::Call {
            function: Function::OrValue,
            args,
        } => {
            let [base, default] = args.as_slice() else {
                return Err(fault(String::from("invalid optional default")));
            };
            match concrete(eval_expr(base, bindings)?, bindings)? {
                EvalValue::Null => eval_expr(default, bindings),
                present => Ok(present),
            }
        }
        Expr::Call { function, args } => eval_call(function, args, bindings),
        Expr::List(items) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                values.push(eval_expr(item, bindings)?);
            }
            Ok(EvalValue::List(values))
        }
        Expr::MapLit(entries) => {
            let mut map = BTreeMap::new();
            for (key, value) in entries {
                map.insert(key.clone(), eval_expr(value, bindings)?);
            }
            Ok(EvalValue::Map(map))
        }
        Expr::Struct(fields) => {
            let mut values = Vec::with_capacity(fields.len());
            for (name, value) in fields {
                values.push((name.clone(), eval_expr(value, bindings)?));
            }
            Ok(EvalValue::Struct(values))
        }
        Expr::Tagged { case, fields, .. } => {
            let mut payload = Vec::with_capacity(fields.len());
            for (name, value) in fields {
                payload.push((name.clone(), eval_expr(value, bindings)?));
            }
            Ok(EvalValue::TaggedUnion {
                case: case.clone(),
                payload,
            })
        }
        Expr::Is { expr, target } => {
            // Type tests judge the retained logical value, including nullable
            // fields' branch witnesses; comparison unwrapping destroys them.
            let value =
                materialize_deep(eval_expr(expr, bindings)?, bindings, true)?.into_value()?;
            match target.as_ref() {
                NarrowTarget::Type(target) => target
                    .ty()
                    .is_instance(&value, target.discriminator())
                    .map(EvalValue::Bool)
                    .map_err(narrowing_fault),
                NarrowTarget::Case { name, payload } => match narrow_case(value, name, payload) {
                    Ok(_) => Ok(EvalValue::Bool(true)),
                    Err(error) if error.is_mismatch() => Ok(EvalValue::Bool(false)),
                    Err(error) => Err(narrowing_fault(error)),
                },
            }
        }
        Expr::As {
            expr: operand,
            target,
        }
        | Expr::TryAs {
            expr: operand,
            target,
        } => {
            let value = if let Expr::As { .. } = expr
                && let NarrowTarget::Type(ty) = target.as_ref()
                && matches!(ty.ty(), DataType::Bytes(_))
                && let Expr::List(items) = operand.as_ref()
            {
                let mut bytes = Vec::with_capacity(items.len());
                for item in items {
                    let EvalValue::Uint(n) = concrete(eval_expr(item, bindings)?, bindings)? else {
                        return Err(fault(String::from("a byte array element must be a byte")));
                    };
                    bytes.push(u8::try_from(n).map_err(|_| {
                        fault(String::from("a byte array element is out of range"))
                    })?);
                }
                Value::Bytes(bytes)
            } else {
                materialize_deep(eval_expr(operand, bindings)?, bindings, true)?.into_value()?
            };
            match narrow_value(value, target, matches!(expr, Expr::TryAs { .. })) {
                Ok(v) => Ok(EvalValue::from(v)),
                Err(e) if matches!(expr, Expr::TryAs { .. }) && e.is_mismatch() => {
                    Ok(EvalValue::Null)
                }
                Err(e) => Err(narrowing_fault(e)),
            }
        }
    }
}

fn narrow_value(
    value: Value,
    target: &NarrowTarget,
    fallible: bool,
) -> Result<Value, NarrowingFailure> {
    let ty = match target {
        NarrowTarget::Type(ty) => ty,
        NarrowTarget::Case { name, payload } => return narrow_case(value, name, payload),
    };
    let converted = if let Some(source) = ty.source() {
        source.convert_value(value, ty.ty())
    } else if fallible
        && ((ty.ty().is_numeric() && !matches!(value, Value::StructuralUnion { .. }))
            || matches!(
                (ty.ty(), &value),
                (DataType::Struct(_), Value::Map(_) | Value::Struct(_))
            ))
    {
        ty.ty().read_materialized(value)
    } else {
        return ty.ty().narrow(value, ty.discriminator());
    };
    converted.ok_or_else(|| NarrowingFailure::NoMatch {
        target: Box::new(ty.ty().clone()),
    })
}

fn eval_index(
    base: &Expr,
    index: &Expr,
    bindings: &dyn Bindings,
    optional: bool,
) -> Result<EvalValue, Error> {
    let base = concrete(eval_expr(base, bindings)?, bindings)?;
    if optional && matches!(base, EvalValue::Null) {
        return Ok(EvalValue::Null);
    }
    let index = concrete(eval_expr(index, bindings)?, bindings)?;
    let (selected, missing) = match (base, index) {
        (EvalValue::Bytes(bytes), EvalValue::Int(i)) => (
            usize::try_from(i)
                .ok()
                .and_then(|i| bytes.get(i))
                .map(|b| EvalValue::Uint(u64::from(*b))),
            "byte index out of range",
        ),
        (EvalValue::Bytes(bytes), EvalValue::Uint(i)) => (
            usize::try_from(i)
                .ok()
                .and_then(|i| bytes.get(i))
                .map(|b| EvalValue::Uint(u64::from(*b))),
            "byte index out of range",
        ),
        (EvalValue::List(items), EvalValue::Int(i)) => (
            usize::try_from(i)
                .ok()
                .and_then(|i| items.into_iter().nth(i)),
            "list index out of range",
        ),
        (EvalValue::List(items), EvalValue::Uint(i)) => (
            usize::try_from(i)
                .ok()
                .and_then(|i| items.into_iter().nth(i)),
            "list index out of range",
        ),
        (EvalValue::Struct(fields), EvalValue::String(key)) => (
            fields
                .into_iter()
                .find(|(name, _)| name == &key)
                .map(|(_, v)| v),
            "no member with that name",
        ),
        (EvalValue::Map(mut map), EvalValue::String(key)) => (map.remove(&key), "no such map key"),
        (EvalValue::Map(map), _) if map.is_empty() => (None, "no such map key"),
        (EvalValue::KeyedMap(entries), key) => (
            entries
                .into_iter()
                .find(|(candidate, _)| values_equal(candidate, &key))
                .map(|(_, value)| value),
            "no such map key",
        ),
        (base, index) => {
            return Err(fault(format!(
                "cannot index {} with {}",
                base.kind_name(),
                index.kind_name()
            )));
        }
    };
    match selected {
        Some(value) => Ok(value),
        None if optional => Ok(EvalValue::Null),
        None => Err(fault(String::from(missing))),
    }
}

fn narrow_case(
    value: Value,
    expected: &str,
    payload: &DataType,
) -> Result<Value, NarrowingFailure> {
    let value = match value {
        Value::StructuralUnion { value, .. } => *value,
        value => value,
    };
    match value {
        Value::TaggedUnion(tagged) if tagged.case == expected => {
            let case = tagged.case;
            let fields = tagged.payload;
            let value = Value::Struct(fields);
            if let Err(violation) = payload.check_value_type("case payload", &value) {
                Err(NarrowingFailure::CasePayload {
                    case,
                    violation: Box::new(violation),
                })
            } else {
                Ok(value)
            }
        }
        Value::TaggedUnion(tagged) => Err(NarrowingFailure::CaseMismatch {
            expected: expected.to_string(),
            found: tagged.case,
        }),
        _ => Err(NarrowingFailure::NoMatch {
            target: Box::new(payload.clone()),
        }),
    }
}

fn eval_binary(
    op: BinaryOp,
    left: &Expr,
    right: &Expr,
    number_types: Option<&(DataType, DataType)>,
    bindings: &dyn Bindings,
) -> Result<EvalValue, Error> {
    use BinaryOp::{Add, And, Div, Eq, Ge, Gt, Le, Lt, Mul, Ne, Or, Rem, Sub};
    if matches!(op, And | Or) {
        let EvalValue::Bool(lhs) = concrete(eval_expr(left, bindings)?, bindings)? else {
            return Err(fault(String::from("logic needs booleans")));
        };
        return match (op, lhs) {
            (And, false) => Ok(EvalValue::Bool(false)),
            (Or, true) => Ok(EvalValue::Bool(true)),
            _ => match concrete(eval_expr(right, bindings)?, bindings)? {
                EvalValue::Bool(rhs) => Ok(EvalValue::Bool(rhs)),
                _ => Err(fault(String::from("logic needs booleans"))),
            },
        };
    }
    if let Some((lt, rt)) = number_types {
        if !matches!(op, Eq | Ne) {
            let lhs = concrete(eval_expr(left, bindings)?, bindings)?;
            let rhs = concrete(eval_expr(right, bindings)?, bindings)?;
            let (EvalValue::Double(a), EvalValue::Double(b)) = (lhs, rhs) else {
                return Err(fault(String::from(
                    "binary32 arithmetic requires two floats",
                )));
            };
            if numeric(lt, rt) == Some(DataType::HALF) {
                let result = match op {
                    Add => a + b,
                    Sub => a - b,
                    Mul => a * b,
                    Div => a / b,
                    Rem => a % b,
                    _ => return Err(fault(String::from("invalid binary16 operation"))),
                };
                return Ok(EvalValue::Double(crate::datatype::numeric::half(result)));
            }
            let (a, b) = (a as f32, b as f32);
            let result = match op {
                Add => a + b,
                Sub => a - b,
                Mul => a * b,
                Div => a / b,
                Rem => a % b,
                _ => return Err(fault(String::from("invalid binary32 operation"))),
            };
            return Ok(EvalValue::Double(f64::from(result)));
        }
        // Select the schema of each retained branch before consuming its
        // value: a fixed decimal and a number have the same payload tags.
        let lhs = materialize_deep(eval_expr(left, bindings)?, bindings, true)?;
        let rhs = materialize_deep(eval_expr(right, bindings)?, bindings, true)?;
        let same = equality::expression_equal(&lhs, lt, &rhs, rt);
        return Ok(EvalValue::Bool(if op == Eq { same } else { !same }));
    }
    let lhs = concrete_deep(eval_expr(left, bindings)?, bindings)?;
    if op == BinaryOp::In {
        // A key lookup does not read the values, even if one is still lazy.
        let container = concrete(eval_expr(right, bindings)?, bindings)?;
        let found = match container {
            EvalValue::List(items) => {
                for item in items {
                    if structural_values_equal(&lhs, &concrete_deep(item, bindings)?, true) {
                        return Ok(EvalValue::Bool(true));
                    }
                }
                false
            }
            EvalValue::Bytes(bytes) => bytes
                .iter()
                .any(|b| structural_values_equal(&lhs, &EvalValue::Uint(u64::from(*b)), true)),
            EvalValue::Map(entries) => {
                matches!(lhs, EvalValue::String(ref key) if entries.contains_key(key))
            }
            EvalValue::KeyedMap(entries) => entries.iter().any(|(key, _)| values_equal(&lhs, key)),
            other => {
                return Err(fault(format!(
                    "`in` needs an array or map, not {}",
                    other.kind_name()
                )));
            }
        };
        return Ok(EvalValue::Bool(found));
    }
    let rhs = concrete_deep(eval_expr(right, bindings)?, bindings)?;
    match op {
        Eq => Ok(EvalValue::Bool(structural_values_equal(&lhs, &rhs, true))),
        Ne => Ok(EvalValue::Bool(!structural_values_equal(&lhs, &rhs, true))),
        Lt | Le | Gt | Ge => {
            let ordering = compare(&lhs, &rhs)?;
            Ok(EvalValue::Bool(match op {
                Lt => ordering.is_lt(),
                Le => ordering.is_le(),
                Gt => ordering.is_gt(),
                _ => ordering.is_ge(),
            }))
        }
        Add | Sub | Mul | Div | Rem => arithmetic(op, lhs, rhs),
        And | Or | BinaryOp::In => unreachable!("handled above"),
    }
}

fn eval_call<'a>(
    mut function: &'a Function,
    mut args: &'a [Expr],
    bindings: &dyn Bindings,
) -> Result<EvalValue, Error> {
    // A chain of scalar constructors/renderers has one input and no branches.
    // Unwind it in evaluation order instead of spending one evaluator frame
    // per conversion. The ordinary single call allocates no pending frames.
    let mut pending = Vec::new();
    while let [
        Expr::Call {
            function: inner,
            args: operands,
        },
    ] = args
        && !matches!(
            inner,
            Function::OrValue | Function::OptionalIndex | Function::OptionalMember
        )
    {
        pending.push((function, args));
        function = inner;
        args = operands;
    }
    let mut values = Vec::with_capacity(args.len());
    for arg in args {
        let arg = if *function == Function::String {
            float_width_operand(arg).map_or(arg, |(operand, _)| operand)
        } else {
            arg
        };
        values.push(concrete(eval_expr(arg, bindings)?, bindings)?);
    }
    let mut value = apply_runtime_function(function, args, &values)?;
    for (function, args) in pending.into_iter().rev() {
        value = apply_runtime_function(function, args, &[concrete(value, bindings)?])?;
    }
    Ok(value)
}

fn apply_runtime_function(
    function: &Function,
    args: &[Expr],
    values: &[EvalValue],
) -> Result<EvalValue, Error> {
    let result = apply_function(function, args, values);
    if matches!(
        function,
        Function::Timestamp | Function::Duration | Function::Decimal
    ) && matches!(values, [EvalValue::String(_)])
    {
        // Evaluating the argument has already succeeded. Only a malformed
        // spelling is absence, never an error in the argument expression.
        return Ok(result.unwrap_or(EvalValue::Null));
    }
    result
}

fn apply_function(
    function: &Function,
    args: &[Expr],
    values: &[EvalValue],
) -> Result<EvalValue, Error> {
    match (function, values) {
        (Function::Contains, [EvalValue::String(s), EvalValue::String(t)]) => {
            Ok(EvalValue::Bool(s.contains(t)))
        }
        (Function::StartsWith, [EvalValue::String(s), EvalValue::String(t)]) => {
            Ok(EvalValue::Bool(s.starts_with(t)))
        }
        (Function::EndsWith, [EvalValue::String(s), EvalValue::String(t)]) => {
            Ok(EvalValue::Bool(s.ends_with(t)))
        }
        (Function::Member, [EvalValue::Struct(fields), EvalValue::String(key)]) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
            .ok_or_else(|| fault(format!("no member `{key}`"))),
        (Function::Member, [EvalValue::Map(map), EvalValue::String(key)]) => map
            .get(key)
            .cloned()
            .ok_or_else(|| fault(format!("no member `{key}`"))),
        (Function::String, [value]) => render_scalar(
            value,
            float_width_operand(&args[0])
                .map_or(crate::datatype::FloatType::Binary64, |(_, width)| width),
        ),
        (Function::Has, [EvalValue::Map(map), EvalValue::String(key)]) => {
            Ok(EvalValue::Bool(map.contains_key(key)))
        }
        (Function::Has, [EvalValue::Struct(fields), EvalValue::String(key)]) => {
            Ok(EvalValue::Bool(fields.iter().any(|(name, _)| name == key)))
        }
        (Function::Has, [EvalValue::KeyedMap(entries), EvalValue::String(key)]) => {
            Ok(EvalValue::Bool(entries.iter().any(
                |(name, _)| matches!(name, EvalValue::String(name) if name == key),
            )))
        }
        (Function::Asset, _) => Err(fault(String::from(
            "an asset call reached evaluation before build-time binding",
        ))),
        (Function::Duration, [EvalValue::String(input)]) => parse_duration(input)
            .map(EvalValue::Duration)
            .map_err(|error| fault(String::from(error.message()))),
        (Function::Timestamp, [EvalValue::String(input)]) => {
            parse_timestamp(input).map(EvalValue::Timestamp)
        }
        (Function::Decimal, [EvalValue::String(input)]) => {
            match crate::json::parse_declared_number(input) {
                Ok(crate::json::DeclaredNumber::Int(value)) => Ok(EvalValue::Int(value)),
                Ok(crate::json::DeclaredNumber::Decimal { unscaled, scale }) => {
                    Ok(EvalValue::Decimal { unscaled, scale })
                }
                Err(reason) => Err(fault(alloc::format!(
                    "the string is not an exact decimal: {reason}"
                ))),
            }
        }
        (Function::Size, [EvalValue::String(input)]) => {
            Ok(EvalValue::Int(input.chars().count() as i64))
        }
        (Function::Size, [EvalValue::Bytes(bytes)]) => Ok(EvalValue::Int(bytes.len() as i64)),
        (Function::Size, [EvalValue::List(items)]) => Ok(EvalValue::Int(items.len() as i64)),
        (Function::Size, [EvalValue::Map(map)]) => Ok(EvalValue::Int(map.len() as i64)),
        (Function::Size, [EvalValue::KeyedMap(map)]) => Ok(EvalValue::Int(map.len() as i64)),
        (Function::Size, [EvalValue::Struct(fields)]) => Ok(EvalValue::Int(fields.len() as i64)),
        (function, values) => Err(fault(format!(
            "`{function}` does not accept [{}]",
            values
                .iter()
                .map(EvalValue::kind_name)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn values_equal(lhs: &EvalValue, rhs: &EvalValue) -> bool {
    structural_values_equal(lhs, rhs, false)
}

fn structural_values_equal(lhs: &EvalValue, rhs: &EvalValue, variant: bool) -> bool {
    let equal = |a: &EvalValue, b: &EvalValue| structural_values_equal(a, b, variant);
    match (lhs, rhs) {
        (EvalValue::Bool(a), EvalValue::Bool(b)) => a == b,
        (EvalValue::Int(a), EvalValue::Int(b)) => a == b,
        (EvalValue::Uint(a), EvalValue::Uint(b)) => a == b,
        (EvalValue::Double(a), EvalValue::Double(b)) => a == b,
        (
            EvalValue::Int(_)
            | EvalValue::Uint(_)
            | EvalValue::Double(_)
            | EvalValue::Decimal { .. },
            EvalValue::Int(_)
            | EvalValue::Uint(_)
            | EvalValue::Double(_)
            | EvalValue::Decimal { .. },
        ) if variant => equality::numeric_values_equal(lhs, rhs),
        (
            EvalValue::Decimal {
                unscaled: a,
                scale: s,
            },
            EvalValue::Decimal {
                unscaled: b,
                scale: t,
            },
        ) => a == b && s == t,
        (EvalValue::String(a), EvalValue::String(b)) => a == b,
        (EvalValue::Bytes(a), EvalValue::Bytes(b)) => a == b,
        (EvalValue::Duration(a), EvalValue::Duration(b)) => a == b,
        (EvalValue::Timestamp(a), EvalValue::Timestamp(b)) => a == b,
        (EvalValue::Date(a), EvalValue::Date(b)) => a == b,
        (EvalValue::Time(a), EvalValue::Time(b)) => a == b,
        (EvalValue::TimestampNtz(a), EvalValue::TimestampNtz(b)) => a == b,
        (
            EvalValue::Interval {
                months: a_months,
                days: a_days,
                nanoseconds: a_nanoseconds,
            },
            EvalValue::Interval {
                months: b_months,
                days: b_days,
                nanoseconds: b_nanoseconds,
            },
        ) => a_months == b_months && a_days == b_days && a_nanoseconds == b_nanoseconds,
        (EvalValue::Uuid(a), EvalValue::Uuid(b)) => a == b,
        (EvalValue::Null, EvalValue::Null) => true,
        (EvalValue::List(a), EvalValue::List(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| equal(x, y))
        }
        (EvalValue::Struct(a), EvalValue::Struct(b)) => {
            // Sorted like the canonical seal — expression `==` must not
            // split two values one identity owns, and stays total on
            // malformed duplicates (see `struct_fields_eq`).
            struct_fields_eq(a, b, |_, x, y| equal(x, y))
        }
        (EvalValue::Map(a), EvalValue::Map(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((ka, va), (kb, vb))| ka == kb && equal(va, vb))
        }
        (EvalValue::KeyedMap(a), EvalValue::KeyedMap(b)) => keyed_map_eq_by(a, b, equal),
        (EvalValue::Map(a), EvalValue::KeyedMap(b))
        | (EvalValue::KeyedMap(b), EvalValue::Map(a)) => a.is_empty() && b.is_empty(),
        (EvalValue::Enum(a), EvalValue::Enum(b)) => a == b,
        (EvalValue::StructuralUnion { value, .. }, other)
        | (other, EvalValue::StructuralUnion { value, .. }) => equal(value, other),
        (
            EvalValue::TaggedUnion {
                case: a_case,
                payload: a_payload,
            },
            EvalValue::TaggedUnion {
                case: b_case,
                payload: b_payload,
            },
        ) => a_case == b_case && struct_fields_eq(a_payload, b_payload, |_, x, y| equal(x, y)),
        _ => false,
    }
}

fn compare(lhs: &EvalValue, rhs: &EvalValue) -> Result<core::cmp::Ordering, Error> {
    match (lhs, rhs) {
        (EvalValue::Int(a), EvalValue::Int(b)) => Ok(a.cmp(b)),
        (EvalValue::Uint(a), EvalValue::Uint(b)) => Ok(a.cmp(b)),
        (EvalValue::Double(a), EvalValue::Double(b)) => a
            .partial_cmp(b)
            .ok_or_else(|| fault(String::from("NaN is not ordered"))),
        (EvalValue::String(a), EvalValue::String(b)) => Ok(a.cmp(b)),
        (EvalValue::Duration(a), EvalValue::Duration(b)) => Ok(a.cmp(b)),
        (EvalValue::Timestamp(a), EvalValue::Timestamp(b)) => Ok(a.cmp(b)),
        (lhs, rhs) => Err(fault(format!(
            "cannot order {} against {}",
            lhs.kind_name(),
            rhs.kind_name()
        ))),
    }
}

fn arithmetic(op: BinaryOp, lhs: EvalValue, rhs: EvalValue) -> Result<EvalValue, Error> {
    use BinaryOp::{Add, Div, Mul, Rem, Sub};
    let overflow = || fault(String::from("integer overflow"));
    let time_overflow = || Error {
        kind: ErrorKind::TimeOutOfRange,
        message: String::from("the temporal result exceeds its carrier"),
    };
    match (op, lhs, rhs) {
        (Add, EvalValue::Int(a), EvalValue::Int(b)) => {
            a.checked_add(b).map(EvalValue::Int).ok_or_else(overflow)
        }
        (Sub, EvalValue::Int(a), EvalValue::Int(b)) => {
            a.checked_sub(b).map(EvalValue::Int).ok_or_else(overflow)
        }
        (Mul, EvalValue::Int(a), EvalValue::Int(b)) => {
            a.checked_mul(b).map(EvalValue::Int).ok_or_else(overflow)
        }
        (Div, EvalValue::Int(a), EvalValue::Int(b)) => a
            .checked_div(b)
            .map(EvalValue::Int)
            .ok_or_else(|| fault(String::from("division by zero"))),
        (Rem, EvalValue::Int(a), EvalValue::Int(b)) => a
            .checked_rem(b)
            .map(EvalValue::Int)
            .ok_or_else(|| fault(String::from("division by zero"))),
        (Add, EvalValue::Uint(a), EvalValue::Uint(b)) => {
            a.checked_add(b).map(EvalValue::Uint).ok_or_else(overflow)
        }
        (Sub, EvalValue::Uint(a), EvalValue::Uint(b)) => {
            a.checked_sub(b).map(EvalValue::Uint).ok_or_else(overflow)
        }
        (Mul, EvalValue::Uint(a), EvalValue::Uint(b)) => {
            a.checked_mul(b).map(EvalValue::Uint).ok_or_else(overflow)
        }
        (Div, EvalValue::Uint(a), EvalValue::Uint(b)) => a
            .checked_div(b)
            .map(EvalValue::Uint)
            .ok_or_else(|| fault(String::from("division by zero"))),
        (Rem, EvalValue::Uint(a), EvalValue::Uint(b)) => a
            .checked_rem(b)
            .map(EvalValue::Uint)
            .ok_or_else(|| fault(String::from("division by zero"))),
        (Add, EvalValue::Double(a), EvalValue::Double(b)) => Ok(EvalValue::Double(a + b)),
        (Sub, EvalValue::Double(a), EvalValue::Double(b)) => Ok(EvalValue::Double(a - b)),
        (Mul, EvalValue::Double(a), EvalValue::Double(b)) => Ok(EvalValue::Double(a * b)),
        (Div, EvalValue::Double(a), EvalValue::Double(b)) => Ok(EvalValue::Double(a / b)),
        (Rem, EvalValue::Double(a), EvalValue::Double(b)) => Ok(EvalValue::Double(a % b)),
        (Add, EvalValue::String(a), EvalValue::String(b)) => Ok(EvalValue::String(a + &b)),
        (Add, EvalValue::Duration(a), EvalValue::Duration(b)) => a
            .checked_add(b)
            .map(EvalValue::Duration)
            .ok_or_else(overflow),
        (Sub, EvalValue::Duration(a), EvalValue::Duration(b)) => a
            .checked_sub(b)
            .map(EvalValue::Duration)
            .ok_or_else(overflow),
        (Add, EvalValue::Timestamp(a), EvalValue::Duration(b))
        | (Add, EvalValue::Duration(b), EvalValue::Timestamp(a)) => a
            .checked_add(crate::time::Duration::from_nanoseconds(b))
            .map(EvalValue::Timestamp)
            .ok_or_else(time_overflow),
        (Sub, EvalValue::Timestamp(a), EvalValue::Duration(b)) => a
            .checked_sub(crate::time::Duration::from_nanoseconds(b))
            .map(EvalValue::Timestamp)
            .ok_or_else(time_overflow),
        (Sub, EvalValue::Timestamp(a), EvalValue::Timestamp(b)) => a
            .checked_duration_since(b)
            .map(|duration| EvalValue::Duration(duration.as_nanoseconds()))
            .ok_or_else(time_overflow),
        (op, lhs, rhs) => Err(fault(format!(
            "`{op}` does not accept {} and {}",
            lhs.kind_name(),
            rhs.kind_name()
        ))),
    }
}

fn fault(message: String) -> Error {
    Error {
        kind: ErrorKind::Evaluation,
        message,
    }
}

fn narrowing_fault(reason: NarrowingFailure) -> Error {
    Error {
        message: reason.to_string(),
        kind: ErrorKind::Narrowing(reason),
    }
}

// ===== time parsing =====

#[derive(Debug, PartialEq, Eq)]
enum DurationError {
    Invalid,
    Subnanosecond,
}

impl DurationError {
    fn message(&self) -> &'static str {
        match self {
            Self::Invalid => "the string is not a valid duration",
            Self::Subnanosecond => "each duration component must resolve to whole nanoseconds",
        }
    }
}

/// Reads each decimal component exactly before summing; the leading minus
/// applies to the entire duration, including the magnitude of `i64::MIN`.
fn parse_duration(input: &str) -> Result<i64, DurationError> {
    use DurationError::{Invalid, Subnanosecond};
    let (negative, mut rest) = input
        .strip_prefix('-')
        .map_or((false, input), |s| (true, s));
    if rest.is_empty() {
        return Err(Invalid);
    }
    let mut total = 0u64;
    while !rest.is_empty() {
        let end = rest
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        let (number, suffix) = rest.split_at(end);
        let end = suffix.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (unit, next) = suffix.split_at(end);
        let scale: u64 = match unit {
            "ns" => 1,
            "us" => 1_000,
            "ms" => 1_000_000,
            "s" => 1_000_000_000,
            "m" => 60_000_000_000,
            "h" => 3_600_000_000_000,
            _ => return Err(Invalid),
        };
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        if (whole.is_empty() && fraction.is_empty())
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(Invalid);
        }
        let units = if whole.is_empty() {
            0
        } else {
            whole.parse::<u64>().map_err(|_| Invalid)?
        };
        // Multiply from the least significant decimal digit. Each discarded
        // digit must be zero, and the carry stays smaller than one unit even
        // for long fractions or units that are not powers of ten (m, h).
        let mut nanos = 0;
        for digit in fraction.bytes().rev() {
            let product = u64::from(digit - b'0') * scale + nanos;
            if !product.is_multiple_of(10) {
                return Err(Subnanosecond);
            }
            nanos = product / 10;
        }
        total = units
            .checked_mul(scale)
            .and_then(|n| n.checked_add(nanos))
            .and_then(|n| total.checked_add(n))
            .ok_or(Invalid)?;
        rest = next;
    }
    if negative && total == i64::MIN.unsigned_abs() {
        return Ok(i64::MIN);
    }
    let signed = i64::try_from(total).map_err(|_| Invalid)?;
    Ok(if negative { -signed } else { signed })
}

/// Parses the one civil spelling shared with typed JSON responses.
fn parse_timestamp(input: &str) -> Result<crate::time::Timestamp, Error> {
    crate::time::Timestamp::parse_utc(input)
        .ok_or_else(|| fault(String::from("the string is not a valid UTC timestamp")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_numeric_conversion_preserves_values_in_both_directions() {
        let test = |src, from: DataType, value: EvalValue, expected: Value| {
            let sig = Signature::new().with("x", from);
            let tree = compile(src, &sig).unwrap();
            assert_eq!(
                rederive_type(&tree.root, &sig),
                Some(tree.ty.clone()),
                "{src}"
            );
            let actual = eval(&tree, &BTreeMap::from([("x".into(), value)]))
                .unwrap()
                .into_value()
                .unwrap();
            let Value::StructuralUnion { value, .. } = actual else {
                panic!("missing optional: {actual:?}");
            };
            assert_eq!(*value, expected, "{src}");
        };
        test(
            "x as? int",
            DataType::UINT,
            EvalValue::Uint(7),
            Value::Int(7),
        );
        test(
            "x as? int",
            DataType::UINT,
            EvalValue::Uint(u64::MAX),
            Value::Null,
        );
        test("x as? uint", DataType::INT, EvalValue::Int(-1), Value::Null);
        test(
            "x as? decimal",
            DataType::DOUBLE,
            EvalValue::Double(0.1),
            Value::Decimal {
                unscaled: 1,
                scale: 1,
            },
        );
        test(
            "x as? int",
            DataType::DOUBLE,
            EvalValue::Double(7.0),
            Value::Int(7),
        );
        test(
            "x as? int",
            DataType::DOUBLE,
            EvalValue::Double(7.5),
            Value::Null,
        );
        test(
            "x as? double",
            DataType::LONG,
            EvalValue::Int(1_i64 << 53),
            Value::Double((1_i64 << 53) as f64),
        );
        test(
            "x as? double",
            DataType::LONG,
            EvalValue::Int((1_i64 << 53) + 1),
            Value::Null,
        );
        test(
            "x as? double",
            DataType::Number,
            EvalValue::Decimal {
                unscaled: 19990,
                scale: 3,
            },
            Value::Double(19.99),
        );
        test(
            "x as? decimal(5,2)",
            DataType::INT,
            EvalValue::Int(7),
            Value::Decimal {
                unscaled: 700,
                scale: 2,
            },
        );
        test(
            "x as? int",
            DataType::DOUBLE,
            EvalValue::Double(f64::INFINITY),
            Value::Null,
        );
    }

    #[test]
    fn exact_number_comparisons_are_validated_in_their_own_domain() {
        let sig = |a, b| Signature::new().with("a", a).with("b", b);
        let numbers = sig(DataType::Number, DataType::Number);
        let dynamic = sig(DataType::Variant, DataType::Variant);
        let values = BTreeMap::from([
            (String::from("a"), EvalValue::Uint(7)),
            (String::from("b"), EvalValue::Int(7)),
        ]);
        for (source, expected) in [("a == b", true), ("a != b", false)] {
            let number = compile(source, &numbers).unwrap();
            assert_eq!(rederive_type(&number.root, &numbers), Some(DataType::Bool));
            for wrong in [
                &dynamic,
                &sig(DataType::UINT, DataType::INT),
                &sig(DataType::Number, DataType::DOUBLE),
            ] {
                assert_eq!(rederive_type(&number.root, wrong), None);
            }
            assert_eq!(eval(&number, &values).unwrap(), EvalValue::Bool(expected));
            let ordinary = compile(source, &dynamic).unwrap();
            assert_eq!(eval(&ordinary, &values).unwrap(), EvalValue::Bool(expected));
        }
    }

    #[test]
    fn scalar_string_recovers_declared_scales_instants_and_duration_extremes() {
        let sig = Signature::new();
        let empty = BTreeMap::new();
        for (literal, expected) in [
            ("decimal(\"2.50\")", "2.50"),
            ("decimal(\"1e20\")", "1e20"),
            (
                "decimal(\"100000000000000000000\")",
                "100000000000000000000",
            ),
            ("decimal(\"-0.0001\")", "-0.0001"),
            (
                "timestamp(\"0001-01-01T00:00:00Z\")",
                "0001-01-01T00:00:00Z",
            ),
            (
                "timestamp(\"9999-12-31T23:59:59.999999999Z\")",
                "9999-12-31T23:59:59.999999999Z",
            ),
            ("duration(\"1m1ms\")", "60.001s"),
        ] {
            let rendered = compile(&format!("string({literal})"), &sig).unwrap();
            assert_eq!(
                eval(&rendered, &empty).unwrap(),
                EvalValue::String(expected.into())
            );
            let constructor = literal.split_once('(').unwrap().0;
            let round_trip = compile(
                &format!("{constructor}(string({literal})) == {literal}"),
                &sig,
            )
            .unwrap();
            assert_eq!(eval(&round_trip, &empty).unwrap(), EvalValue::Bool(true));
        }
        let sig = Signature::new().with("d", DataType::DURATION);
        let tree = compile("duration(string(d)) == d", &sig).unwrap();
        for nanos in [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX] {
            let bindings = BTreeMap::from([("d".into(), EvalValue::Duration(nanos))]);
            assert_eq!(eval(&tree, &bindings).unwrap(), EvalValue::Bool(true));
        }
        let sig = Signature::new().with("t", DataType::TIMESTAMP);
        let tree = compile("string(t)", &sig).unwrap();
        let t = crate::time::Timestamp::parse_utc("0000-12-31T23:59:59Z").unwrap();
        assert!(
            eval(
                &tree,
                &BTreeMap::from([("t".into(), EvalValue::Timestamp(t))])
            )
            .is_err()
        );
    }

    #[test]
    fn scalar_string_uses_declared_float_width_not_the_carrier() {
        let single = compile("string(x)", &Signature::new().with("x", DataType::FLOAT)).unwrap();
        let double = compile("string(x)", &Signature::new().with("x", DataType::DOUBLE)).unwrap();
        let carrier = f64::from(2.1_f32);
        let x = BTreeMap::from([("x".into(), EvalValue::Double(carrier))]);
        assert_eq!(eval(&single, &x).unwrap(), EvalValue::String("2.1".into()));
        assert_eq!(
            eval(&double, &x).unwrap(),
            EvalValue::String("2.0999999046325684".into())
        );
        for (n, text) in [
            (f64::NAN, "NaN"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
            (-0.0, "-0"),
        ] {
            let x = BTreeMap::from([("x".into(), EvalValue::Double(n))]);
            assert_eq!(eval(&single, &x).unwrap(), EvalValue::String(text.into()));
            assert_eq!(eval(&double, &x).unwrap(), EvalValue::String(text.into()));
        }
    }

    #[test]
    fn rendering_width_never_waives_an_authored_float_assertion() {
        let sig = Signature::new()
            .with("x", DataType::FLOAT)
            .with("wide", DataType::DOUBLE);
        let values = BTreeMap::from([
            ("x".into(), EvalValue::Double(0.5)),
            ("wide".into(), EvalValue::Double(0.1)),
        ]);
        assert!(
            compile("string(wide as float)", &sig).unwrap_err()[0]
                .message
                .contains("can fail")
        );
        let guarded = after_is(&sig, "wide is float");
        let computed = compile("string((x / (5.0 as float)) as float)", &sig).unwrap();
        assert_eq!(rederive_type(&computed.root, &sig), Some(DataType::String));
        assert_eq!(
            eval(&computed, &values).unwrap(),
            EvalValue::String("0.1".into())
        );
        let guarded = compile("string(wide as float)", &guarded).unwrap();
        assert_eq!(rederive_type(&guarded.root, &sig), Some(DataType::String));
        assert!(matches!(
            eval(&guarded, &values).unwrap_err().kind,
            ErrorKind::Narrowing(_)
        ));
        let width = compile("string(x)", &sig).unwrap();
        assert_eq!(
            rederive_type(&width.root, &Signature::new().with("x", DataType::DOUBLE)),
            None
        );
    }

    #[test]
    fn scalar_string_has_no_quotes_integer_suffixes_or_enum_type_prefix() {
        let status = crate::datatype::EnumType::new(vec![String::from("Cancelled")]).unwrap();
        for (ty, value, expected) in [
            (DataType::String, EvalValue::String("as is".into()), "as is"),
            (
                DataType::CONTENT_TYPE,
                EvalValue::String("image/png".into()),
                "image/png",
            ),
            (DataType::Bool, EvalValue::Bool(false), "false"),
            (
                DataType::LONG,
                EvalValue::Int(i64::MIN),
                "-9223372036854775808",
            ),
            (
                DataType::ULONG,
                EvalValue::Uint(u64::MAX),
                "18446744073709551615",
            ),
            (
                DataType::Enum(status),
                EvalValue::Enum("Cancelled".into()),
                "Cancelled",
            ),
        ] {
            let tree = compile("string(x)", &Signature::new().with("x", ty)).unwrap();
            assert_eq!(
                eval(&tree, &BTreeMap::from([("x".into(), value)])).unwrap(),
                EvalValue::String(expected.into())
            );
        }
    }

    #[test]
    fn scalar_string_refuses_unsupported_types_even_in_a_transported_call() {
        use crate::datatype::{DateUnit, IntervalUnit, TemporalType, TimeUnit, TimeZone};
        let args = vec![Expr::Path(vec![String::from("x")])];
        let call = Expr::Call {
            function: Function::String,
            args,
        };
        for ty in [
            DataType::Null,
            DataType::Variant,
            DataType::BYTES,
            DataType::Uuid,
            DataType::String.optional().unwrap(),
            DataType::array(DataType::String),
            DataType::Temporal(TemporalType::Date(DateUnit::Day)),
            DataType::Temporal(TemporalType::Time(TimeUnit::Second)),
            DataType::Temporal(TemporalType::TimestampNtz(TimeUnit::Second)),
            DataType::Temporal(TemporalType::Interval(IntervalUnit::DayTime)),
            DataType::Temporal(TemporalType::Timestamp {
                unit: TimeUnit::Second,
                zone: TimeZone::named("Europe/Paris").unwrap(),
            }),
        ] {
            let sig = Signature::new().with("x", ty);
            assert!(compile("string(x)", &sig).is_err());
            assert_eq!(rederive_type(&call, &sig), None);
        }
        // Omitting the width witness would render a genuine float as a double.
        assert_eq!(
            rederive_type(&call, &Signature::new().with("x", DataType::FLOAT)),
            None
        );
    }

    #[test]
    fn scalar_string_nests_within_the_existing_expression_budget() {
        let sig = Signature::new().with("x", DataType::String);
        let count = MAX_EXPRESSION_DEPTH - 1;
        let source = format!("{}x{}", "string(".repeat(count), ")".repeat(count));
        let tree = compile(&source, &sig).unwrap();
        let x = BTreeMap::from([("x".into(), EvalValue::String("ok".into()))]);
        assert_eq!(eval(&tree, &x).unwrap(), EvalValue::String("ok".into()));
        assert!(compile(&format!("string({source})"), &sig).is_err());
    }

    #[test]
    fn lazy_structural_reads_agree_with_state_and_preserve_union_carriers() {
        use core::cell::Cell;

        struct LazyRead {
            value: Value,
            loads: Cell<usize>,
        }
        impl Bindings for LazyRead {
            fn get(&self, name: &str) -> Result<Option<EvalValue>, Error> {
                Ok(match name {
                    "data" | "copy" => Some(EvalValue::Payload(PayloadSource::Input)),
                    "saved" => Some(EvalValue::from(self.value.clone())),
                    _ => None,
                })
            }
            fn payload(&self, reference: &PayloadSource) -> Result<EvalValue, Error> {
                assert_eq!(reference, &PayloadSource::Input);
                self.loads.set(self.loads.get() + 1);
                Ok(EvalValue::from(self.value.clone()))
            }
        }
        let leaf = DataType::Struct(
            StructType::new(vec![TypeField::new("id", DataType::String)]).unwrap(),
        );
        let row = DataType::Struct(
            StructType::new(vec![
                TypeField::new("id", DataType::String),
                TypeField::new("child", leaf),
                TypeField::new("tags", DataType::array(DataType::String)),
            ])
            .unwrap(),
        );
        let row_value = Value::Struct(vec![
            ("id".into(), Value::String("a".into())),
            (
                "child".into(),
                Value::Struct(vec![("id".into(), Value::String("a".into()))]),
            ),
            ("tags".into(), Value::Array(vec![Value::String("a".into())])),
        ]);
        let cat = DataType::Struct(
            StructType::new(vec![TypeField::new("name", DataType::String)]).unwrap(),
        );
        for (selected, value, read, expected) in [
            (
                row.clone(),
                row_value.clone(),
                "ROOT.id",
                EvalValue::String("a".into()),
            ),
            (
                row.clone(),
                row_value.clone(),
                "ROOT.child.id",
                EvalValue::String("a".into()),
            ),
            (
                row.clone(),
                row_value.clone(),
                "has(ROOT.id)",
                EvalValue::Bool(true),
            ),
            (
                row,
                row_value,
                "ROOT.tags[?0].orValue('none')",
                EvalValue::String("a".into()),
            ),
            (
                DataType::array(DataType::String),
                Value::Array(vec![Value::String("a".into())]),
                "ROOT[?0].orValue('none')",
                EvalValue::String("a".into()),
            ),
            (
                DataType::string_map(DataType::String),
                Value::Map(BTreeMap::from([("a".into(), Value::String("a".into()))])),
                "ROOT[?'a'].orValue('none')",
                EvalValue::String("a".into()),
            ),
            (
                DataType::string_map(DataType::String),
                Value::Map(BTreeMap::from([("a".into(), Value::String("a".into()))])),
                "has(ROOT.a)",
                EvalValue::Bool(true),
            ),
            (
                DataType::string_map(DataType::String),
                Value::Map(BTreeMap::new()),
                "has(ROOT.a)",
                EvalValue::Bool(false),
            ),
        ] {
            for (other, absent) in [
                (DataType::Null, Value::Null),
                (
                    cat.clone(),
                    Value::Struct(vec![("name".into(), Value::String("cat".into()))]),
                ),
            ] {
                let input = DataType::structural_union(vec![selected.clone(), other]).unwrap();
                let signature = Signature::new()
                    .with("data", input.clone())
                    .with("copy", input.clone())
                    .with("saved", input.clone())
                    .with_type("Selected", selected.clone())
                    .with_type("Input", input.clone());
                for (value, present) in [(value.clone(), true), (absent, false)] {
                    let retained = input.narrow(value, None).unwrap();
                    let bindings = LazyRead {
                        value: retained.clone(),
                        loads: Cell::new(0),
                    };
                    for source in ["data", "copy", "true ? data : copy", "[data]"] {
                        let tree = compile(source, &signature).unwrap();
                        let result = eval(&tree, &bindings).unwrap();
                        assert_eq!(bindings.loads.get(), 0, "{source}");
                        assert!(matches!(result, EvalValue::Payload(_) | EvalValue::List(_)));
                    }
                    for root in ["data", "copy", "saved"] {
                        let read = read.replace("ROOT", root);
                        let fallback = if matches!(expected, EvalValue::Bool(_)) {
                            "false"
                        } else {
                            "\"none\""
                        };
                        let source = format!("{root} is Selected ? {read} : {fallback}");
                        let tree = compile(&source, &signature).unwrap();
                        let result = eval(&tree, &bindings).unwrap();
                        let wanted = if present {
                            expected.clone()
                        } else if fallback == "false" {
                            EvalValue::Bool(false)
                        } else {
                            EvalValue::String("none".into())
                        };
                        assert_eq!(result, wanted, "{source}");
                    }
                    for (source, wanted) in [("data is Selected", present), ("data is Input", true)]
                    {
                        assert_eq!(
                            eval(&compile(source, &signature).unwrap(), &bindings).unwrap(),
                            EvalValue::Bool(wanted)
                        );
                    }
                    let converted = eval(&compile("data as Input", &signature).unwrap(), &bindings)
                        .unwrap()
                        .into_value()
                        .unwrap();
                    assert_eq!(
                        converted, retained,
                        "a type test/conversion keeps the branch witness"
                    );
                    assert_eq!(bindings.value, retained);
                    let selected_result = eval(
                        &compile_ok(
                            "data as Selected",
                            &after_is(&signature, "data is Selected"),
                        ),
                        &bindings,
                    );
                    assert_eq!(selected_result.is_ok(), present);
                }
            }
        }
    }

    #[test]
    fn optional_tagged_unions_test_presence_and_cases_without_losing_payload_checks() {
        let event = DataType::TaggedUnion(
            TaggedUnionType::new(vec![
                crate::datatype::TaggedCase::new(
                    "Opened",
                    StructType::new(vec![TypeField::new("title", DataType::String)]).unwrap(),
                )
                .unwrap(),
                crate::datatype::TaggedCase::new("Closed", StructType::new(vec![]).unwrap())
                    .unwrap(),
            ])
            .unwrap(),
        );
        let optional = event.clone().optional().unwrap();
        let signature = Signature::new()
            .with("data", optional.clone())
            .with_type("Event", event);
        for (value, present, opened, closed) in [
            (Value::Null, false, false, false),
            (
                Value::TaggedUnion(Box::new(crate::value::TaggedUnionValue {
                    case: "Opened".into(),
                    payload: vec![("title".into(), Value::String("a".into()))],
                })),
                true,
                true,
                false,
            ),
            (
                Value::TaggedUnion(Box::new(crate::value::TaggedUnionValue {
                    case: "Closed".into(),
                    payload: vec![],
                })),
                true,
                false,
                true,
            ),
        ] {
            let bindings = BTreeMap::from([(
                "data".into(),
                EvalValue::from(optional.narrow(value, None).unwrap()),
            )]);
            for (source, expected) in [
                ("data is Event", present),
                ("data is Opened", opened),
                ("data is Closed", closed),
                ("data is Opened && data.title == \"a\"", opened),
            ] {
                let tree = compile(source, &signature).unwrap();
                assert_eq!(rederive_type(&tree.root, &signature), Some(tree.ty.clone()));
                assert_eq!(eval(&tree, &bindings).unwrap(), EvalValue::Bool(expected));
            }
            for (target, present) in [("Event", present), ("Opened", opened)] {
                let source = format!("(data as? {target}) != null");
                let tree = compile_ok(&source, &signature);
                assert_eq!(
                    eval(&tree, &bindings).unwrap(),
                    EvalValue::Bool(present),
                    "{source}"
                );
            }
        }
        assert!(compile("data is Unknown", &signature).is_err());
        for operator in ["is", "as"] {
            let scope = if operator == "as" {
                after_is(&signature, "data is Opened")
            } else {
                signature.clone()
            };
            let mut tree = compile_ok(&format!("data {operator} Opened"), &scope);
            let (Expr::Is { target, .. } | Expr::As { target, .. }) = &mut tree.root else {
                panic!("a narrowing expression")
            };
            let NarrowTarget::Case { payload, .. } = target.as_mut() else {
                panic!("a case target")
            };
            **payload = DataType::Struct(
                StructType::new(vec![TypeField::new("title", DataType::INT)]).unwrap(),
            );
            assert_eq!(rederive_type(&tree.root, &signature), None, "{operator}");
        }
    }

    #[test]
    fn lazy_payload_comparisons_match_materialized_values() {
        struct LazyComparison {
            value: EvalValue,
            other: EvalValue,
        }
        impl Bindings for LazyComparison {
            fn get(&self, name: &str) -> Result<Option<EvalValue>, Error> {
                Ok(match name {
                    "data" => Some(EvalValue::Payload(PayloadSource::Input)),
                    "other" => Some(self.other.clone()),
                    _ => None,
                })
            }
            fn payload(&self, reference: &PayloadSource) -> Result<EvalValue, Error> {
                assert_eq!(reference, &PayloadSource::Input);
                Ok(self.value.clone())
            }
        }
        let wrapped = |value| EvalValue::StructuralUnion {
            branch: if matches!(value, EvalValue::Null) {
                0
            } else {
                1
            },
            value: Box::new(value),
        };
        let signature = Signature::new()
            .with("data", DataType::Variant)
            .with("other", DataType::Variant);
        for value in [
            wrapped(EvalValue::Null),
            wrapped(EvalValue::String("present".into())),
            EvalValue::List(vec![wrapped(EvalValue::Null)]),
            EvalValue::Map(BTreeMap::from([(
                "optional".into(),
                wrapped(EvalValue::Null),
            )])),
            EvalValue::Struct(vec![("optional".into(), wrapped(EvalValue::Null))]),
            EvalValue::TaggedUnion {
                case: "Ready".into(),
                payload: vec![("optional".into(), wrapped(EvalValue::Null))],
            },
        ] {
            let lazy = LazyComparison {
                value: value.clone(),
                other: value.clone(),
            };
            let eager = BTreeMap::from([("data".into(), value.clone()), ("other".into(), value)]);
            for source in [
                "data == other",
                "data != other",
                "[data] == [other]",
                "{\"value\": data} == {\"value\": other}",
                "data == null",
                "data != null",
            ] {
                let tree = compile(source, &signature).unwrap();
                let expected = eval(&tree, &eager).unwrap();
                assert_eq!(eval(&tree, &lazy).unwrap(), expected, "{source}");
            }
        }
        let lazy = LazyComparison {
            value: wrapped(EvalValue::Int(2)),
            other: EvalValue::Int(3),
        };
        for (source, expected) in [
            ("data < other", true),
            ("data <= other", true),
            ("data > other", false),
            ("data >= other", false),
        ] {
            let tree = compile(source, &signature).unwrap();
            assert_eq!(eval(&tree, &lazy).unwrap(), EvalValue::Bool(expected));
        }
        let lazy = LazyComparison {
            value: wrapped(EvalValue::Null),
            other: EvalValue::Null,
        };
        for (source, expected) in [("data == null", true), ("data != null", false)] {
            let tree = compile(source, &signature).unwrap();
            assert_eq!(eval(&tree, &lazy).unwrap(), EvalValue::Bool(expected));
        }
    }

    #[test]
    fn nonempty_collection_literals_check_elements_in_context() {
        let optional = DataType::String.optional().unwrap();
        let signature = Signature::new().with("data", DataType::String);
        let bindings = BTreeMap::from([("data".into(), EvalValue::String("a".into()))]);
        for (source, expected) in [
            ("[null, data]", DataType::array(optional.clone())),
            ("[null]", DataType::array(optional.clone())),
            ("[data]", DataType::array(optional.clone())),
            ("[null, null]", DataType::array(optional.clone())),
            (
                "[[null, data]]",
                DataType::array(DataType::array(optional.clone())),
            ),
            (
                "[{\"first\": null, \"second\": data}]",
                DataType::array(DataType::string_map(optional)),
            ),
            ("[1, 2147483648]", DataType::array(DataType::LONG)),
        ] {
            let tree = compile_with_expected_type(source, &signature, &expected).unwrap();
            assert_eq!(tree.ty, expected, "{source}");
            let value = eval(&tree, &bindings).unwrap().into_value().unwrap();
            assert!(expected.accepts(&value), "{source}: {value:?}");
            assert_eq!(rederive_type(&tree.root, &signature), Some(expected));
        }
        let untyped = compile("[null, \"a\"]", &signature).unwrap();
        assert_eq!(untyped.ty, DataType::array(DataType::Variant));
        assert_eq!(
            untyped.root,
            Expr::List(vec![
                Expr::Literal(Value::Null),
                Expr::Literal(Value::String("a".into()))
            ])
        );
    }

    #[test]
    fn disjoint_fixed_precisions_meet_at_the_free_scale_decimal() {
        use crate::datatype::DecimalType;
        let whole = DataType::Decimal(DecimalType::new(38, 0).unwrap());
        let fraction = DataType::Decimal(DecimalType::new(38, 38).unwrap());
        let sig = Signature::new()
            .with("a", whole.clone())
            .with("b", fraction)
            .with("c", DataType::Bool)
            .with("opt", whole.optional().unwrap());
        for (source, untyped, declared) in [
            ("c ? a : b", DataType::Number, DataType::Number),
            (
                "[a,b]",
                DataType::array(DataType::Number),
                DataType::array(DataType::Number),
            ),
            (
                r#"{ "a": a, "b": b }"#,
                DataType::string_map(DataType::Number),
                DataType::string_map(DataType::Number),
            ),
        ] {
            assert_eq!(compile(source, &sig).unwrap().ty, untyped);
            assert_eq!(
                compile_with_expected_type(source, &sig, &declared)
                    .unwrap()
                    .ty,
                declared
            );
        }
        assert_eq!(
            compile("opt.orValue(b)", &sig).unwrap().ty,
            DataType::Number
        );
        let optional = DataType::Number.optional().unwrap();
        for source in ["opt.orValue(b)", "c ? a : b"] {
            assert_eq!(
                compile_with_expected_type(source, &sig, &optional)
                    .unwrap()
                    .ty,
                DataType::Number
            );
        }
    }

    #[test]
    fn list_symbols_follow_the_expected_element_type() {
        let status = DataType::Enum(
            crate::datatype::EnumType::new(vec!["Pending".into(), "Done".into()]).unwrap(),
        );
        for (source, expected) in [
            ("[Pending, Done]", DataType::array(status.clone())),
            (
                "[[Pending], [Done]]",
                DataType::array(DataType::array(status.clone())),
            ),
        ] {
            let tree = compile_with_expected_type(source, &Signature::new(), &expected).unwrap();
            assert_eq!(tree.ty, expected);
            assert!(expected.accepts(&const_eval(&tree, &BTreeMap::new()).unwrap()));
            assert_eq!(rederive_type(&tree.root, &Signature::new()), Some(expected));
        }
        assert!(
            compile("[Pending]", &Signature::new()).unwrap_err()[0]
                .message
                .contains("not a visible name")
        );
        let signature = Signature::new().with("Pending", DataType::String);
        let expected = DataType::array(status);
        assert!(
            compile_with_expected_type("[Pending]", &signature, &expected).unwrap_err()[0]
                .message
                .contains("both a visible binding and a symbol")
        );
        assert!(
            compile_with_expected_type("[Missing]", &Signature::new(), &expected).unwrap_err()[0]
                .message
                .contains("not a visible name")
        );
    }

    #[test]
    fn optional_enum_context_resolves_symbols_without_selecting_a_wider_union() {
        let status = DataType::Enum(
            crate::datatype::EnumType::new(vec!["Pending".into(), "Done".into()]).unwrap(),
        );
        let optional = status.clone().optional().unwrap();
        let plain = compile_with_expected_type("Pending", &Signature::new(), &status).unwrap();
        let present = compile_with_expected_type("Pending", &Signature::new(), &optional).unwrap();
        assert_eq!(present, plain, "only the symbol context changes");
        for (source, expected) in [
            ("[Pending, null]", DataType::array(optional.clone())),
            (
                "[[Pending, null]]",
                DataType::array(DataType::array(optional.clone())),
            ),
        ] {
            let tree = compile_with_expected_type(source, &Signature::new(), &expected).unwrap();
            assert_eq!(tree.ty, expected);
            assert!(expected.accepts(&const_eval(&tree, &BTreeMap::new()).unwrap()));
            assert_eq!(rederive_type(&tree.root, &Signature::new()), Some(expected));
        }
        for source in [
            "data == Pending",
            "Pending == data",
            "data != Done",
            "Done != data",
        ] {
            let signature = Signature::new().with("data", optional.clone());
            let tree = compile(source, &signature).unwrap();
            let pending = optional
                .narrow(Value::Enum("Pending".into()), None)
                .unwrap();
            let bindings = BTreeMap::from([("data".into(), pending)]);
            assert_eq!(const_eval(&tree, &bindings).unwrap(), Value::Bool(true));
        }
        let conflict = Signature::new().with("Pending", status.clone());
        assert!(
            compile_with_expected_type("Pending", &conflict, &optional).unwrap_err()[0]
                .message
                .contains("both a visible binding and a symbol")
        );
        let wider =
            DataType::structural_union(vec![status, DataType::Null, DataType::INT]).unwrap();
        for (source, expected) in [("Missing", optional), ("Pending", wider)] {
            assert!(
                compile_with_expected_type(source, &Signature::new(), &expected).unwrap_err()[0]
                    .message
                    .contains("not a visible name")
            );
        }
    }

    #[test]
    fn optional_arrays_supply_only_their_enum_element_context() {
        let status = DataType::Enum(
            crate::datatype::EnumType::new(vec!["Pending".into(), "Done".into()]).unwrap(),
        );
        for (source, element) in [
            ("[Pending]", status.clone()),
            ("[Pending, null]", status.clone().optional().unwrap()),
            (
                "[[Pending, null], [Done]]",
                DataType::array(status.clone().optional().unwrap()),
            ),
        ] {
            let array = DataType::array(element);
            let expected = array.clone().optional().unwrap();
            let tree = compile_with_expected_type(source, &Signature::new(), &expected).unwrap();
            assert_eq!(tree.ty, array);
            assert_eq!(rederive_type(&tree.root, &Signature::new()), Some(array));
            let value = const_eval(&tree, &BTreeMap::new()).unwrap();
            assert!(expected.accepts(&expected.narrow(value, None).unwrap()));
        }
        let array = DataType::array(status.clone());
        let expected = array.clone().optional().unwrap();
        let conflict = Signature::new().with("Pending", status);
        assert!(
            compile_with_expected_type("[Pending]", &conflict, &expected).unwrap_err()[0]
                .message
                .contains("both a visible binding and a symbol")
        );
        let wider =
            DataType::structural_union(vec![array, DataType::Null, DataType::String]).unwrap();
        for (source, ty) in [("[Missing]", expected), ("[Pending]", wider)] {
            assert!(
                compile_with_expected_type(source, &Signature::new(), &ty).unwrap_err()[0]
                    .message
                    .contains("not a visible name")
            );
        }
    }

    #[test]
    fn empty_maps_are_expression_atoms_in_every_map_position() {
        for (source, value) in [
            ("size({:})", Value::Int(0)),
            ("size({\"nested\": {:}})", Value::Int(1)),
            ("size([{:}])", Value::Int(1)),
            ("({:}) == {:}", Value::Bool(true)),
        ] {
            let tree = compile(source, &Signature::new()).unwrap();
            assert_eq!(const_eval(&tree, &BTreeMap::new()).unwrap(), value);
        }
        for (source, token) in [("size({:1})", "1"), ("size({:,})", ",")] {
            let errors = compile(source, &Signature::new()).unwrap_err();
            assert_eq!(errors[0].message, "expected `}`");
            assert_eq!(&source[errors[0].range.clone()], token);
        }
    }

    #[test]
    fn optional_collection_access_refusals_quote_the_type_without_an_article() {
        let signature = Signature::new().with(
            "data",
            DataType::array(DataType::String).optional().unwrap(),
        );
        for (source, expected) in [
            ("data[0]", "`array<string>?` cannot be indexed"),
            ("size(data)", "`size` does not accept `array<string>?`"),
        ] {
            let errors = compile(source, &signature).unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].kind, DiagnosticKind::General);
            assert_eq!(errors[0].message, expected);
        }
    }

    #[test]
    fn refusals_display_source_operators_and_types() {
        let signature = Signature::new().with("xs", DataType::array(DataType::String));
        for operator in ["+", "-", "*", "/", "%", "<", "<=", ">", ">=", "&&", "||"] {
            let errors = compile(&format!("xs {operator} xs"), &signature).unwrap_err();
            assert_eq!(
                errors[0].message,
                format!("`{operator}` does not accept array<string> and array<string>")
            );
        }
        for operator in ["!", "-"] {
            let errors = compile(&format!("{operator}xs"), &signature).unwrap_err();
            assert_eq!(
                errors[0].message,
                format!("`{operator}` does not accept array<string>")
            );
        }
        assert_eq!(BinaryOp::Eq.to_string(), "==");
        assert_eq!(BinaryOp::Ne.to_string(), "!=");
        for (source, expected) in [
            ("size(true)", "`size` does not accept `bool`"),
            ("true[0]", "`bool` cannot be indexed"),
        ] {
            assert_eq!(
                compile(source, &signature).unwrap_err()[0].message,
                expected
            );
        }
        let dynamic = Signature::new().with("data", DataType::Variant);
        let bindings = BTreeMap::from([(String::from("data"), EvalValue::Bool(true))]);
        for (source, expected) in [
            ("data + data", "`+` does not accept bool and bool"),
            ("size(data)", "`size` does not accept [bool]"),
        ] {
            let tree = compile(source, &dynamic).unwrap();
            assert_eq!(eval(&tree, &bindings).unwrap_err().message, expected);
        }
    }

    #[test]
    fn empty_case_comparisons_suggest_a_case_test_without_changing_equality() {
        let union = DataType::TaggedUnion(
            TaggedUnionType::new(vec![
                crate::datatype::TaggedCase::new("Editor", StructType::new(vec![]).unwrap())
                    .unwrap(),
                crate::datatype::TaggedCase::new("Writer", StructType::new(vec![]).unwrap())
                    .unwrap(),
            ])
            .unwrap(),
        );
        let signature = Signature::new()
            .with(
                "data",
                DataType::Struct(
                    StructType::new(vec![TypeField::new("by", union.clone())]).unwrap(),
                ),
            )
            .with("other", union);
        for (source, suggestion) in [
            ("data.by != Editor {}", "!(data.by is Editor)"),
            ("data.by == Editor {}", "data.by is Editor"),
            ("true && data.by != Editor {}", "!(data.by is Editor)"),
        ] {
            let errors = compile(source, &signature).unwrap_err();
            assert_eq!(
                errors[0].message,
                format!("a tagged case is tested with `is`: write `{suggestion}`")
            );
            assert!(compile(suggestion, &signature).is_ok());
            assert_eq!(&source[errors[0].range.clone()], "{");
        }
        assert!(compile("data.by != other", &signature).is_ok());
        let errors = compile("data.by != Missing {}", &signature).unwrap_err();
        assert_eq!(errors[0].message, "unexpected trailing input");
    }

    #[test]
    fn member_refusals_distinguish_absence_cases_and_missing_fields() {
        let payload = StructType::new(vec![TypeField::new("title", DataType::String)]).unwrap();
        let open = DataType::Struct(payload.clone());
        let union = DataType::TaggedUnion(
            TaggedUnionType::new(vec![
                crate::datatype::TaggedCase::new("Open", payload).unwrap(),
                crate::datatype::TaggedCase::new("Closed", StructType::new(vec![]).unwrap())
                    .unwrap(),
            ])
            .unwrap(),
        );
        let signature = Signature::new()
            .with_type("Open", open.clone())
            .with("dossier", open.clone().optional().unwrap())
            .with(
                "data",
                DataType::Struct(StructType::new(vec![TypeField::new("u", union)]).unwrap()),
            )
            .with("known", open)
            .with("dynamic", DataType::Variant);
        for (source, message) in [
            (
                "dossier.title",
                "`dossier` may be absent (`Open?`); test it with `dossier is Open` before reading `title`",
            ),
            (
                "data.u.title",
                "`data.u` is a tagged union; test its case with `is`, or read it in a `match`, before reading `title`",
            ),
            ("known.missing", "has no declared member `missing`"),
            ("dynamic.title", "reaches variant; narrow it"),
        ] {
            let errors = compile(source, &signature).unwrap_err();
            assert!(errors[0].message.contains(message), "{source}: {errors:?}");
            assert_eq!(errors[0].range, 0..source.len());
        }
        assert!(compile("dossier is Open ? dossier.title : \"absent\"", &signature).is_ok());
        assert!(compile("data.u is Open ? data.u.title : \"closed\"", &signature).is_ok());
    }

    #[test]
    fn computed_member_selection_has_the_declared_field_type_and_value() {
        let row =
            DataType::Struct(StructType::new(vec![TypeField::new("id", DataType::INT)]).unwrap());
        let signature = Signature::new().with("row", row);
        let bindings = BTreeMap::from([(
            String::from("row"),
            EvalValue::Struct(vec![(String::from("id"), EvalValue::Int(9))]),
        )]);
        let named = compile("row.id", &signature).unwrap();
        let computed = compile("(true ? row : row).id", &signature).unwrap();
        assert_eq!(computed.ty, named.ty);
        assert_eq!(
            eval(&computed, &bindings).unwrap(),
            eval(&named, &bindings).unwrap()
        );
        assert!(compile("(true ? row : row).missing", &signature).is_err());
        assert!(compile("row[\"id\"]", &signature).is_err());
    }

    #[test]
    fn empty_collection_constructors_retain_their_contextual_type() {
        let signature = Signature::new();
        for (source, expected) in [
            ("[]", DataType::array(DataType::String)),
            ("[[]]", DataType::array(DataType::array(DataType::String))),
            ("{}", DataType::string_map(DataType::INT)),
            (
                r#"{"first": []}"#,
                DataType::string_map(DataType::array(DataType::String)),
            ),
            (
                "{}",
                DataType::Map(
                    crate::datatype::MapType::new(DataType::INT, DataType::String).unwrap(),
                ),
            ),
            (
                "[]",
                DataType::Array(crate::datatype::ArrayType::fixed(DataType::String, 0).unwrap()),
            ),
            ("true ? [] : []", DataType::array(DataType::String)),
        ] {
            let tree = compile_with_expected_type(source, &signature, &expected).unwrap();
            assert_eq!(tree.ty, expected, "{source}");
            assert_eq!(
                rederive_type(&tree.root, &signature),
                Some(expected.clone())
            );
            let value = const_eval(&tree, &BTreeMap::new()).unwrap();
            assert!(expected.accepts(&value), "{source}: {value:?}");
        }
    }

    #[test]
    fn empty_collection_context_does_not_retype_nonempty_or_dynamic_values() {
        let array = DataType::array(DataType::String);
        let signature = Signature::new().with("items", DataType::array(DataType::Variant));
        for source in ["items", "[1]", r#"["known"]"#] {
            assert_eq!(
                compile_with_expected_type(source, &signature, &array).unwrap(),
                compile(source, &signature).unwrap(),
                "{source}"
            );
        }
        let fixed =
            DataType::Array(crate::datatype::ArrayType::fixed(DataType::String, 1).unwrap());
        let tree = compile_with_expected_type("[]", &signature, &fixed).unwrap();
        assert!(!tree.ty.is_assignable_to(&fixed));
        let optional = DataType::structural_union(vec![array.clone(), DataType::Null]).unwrap();
        let tree = compile_with_expected_type("[]", &signature, &optional).unwrap();
        assert_eq!(tree.ty, array);
        assert_eq!(rederive_type(&tree.root, &signature), Some(array));
    }

    #[test]
    fn empty_collection_conversions_spend_the_resolved_depth_budget() {
        let signature = Signature::new();
        let expected = DataType::array(DataType::String);
        let accepted = format!("{}[]", "true ? [] : ".repeat(MAX_EXPRESSION_DEPTH - 2));
        let tree = compile_with_expected_type(&accepted, &signature, &expected).unwrap();
        assert_eq!(structural_depth(&tree.root), MAX_EXPRESSION_DEPTH);
        let refused = format!("true ? [] : {accepted}");
        assert_eq!(
            structural_depth(&compile(&refused, &signature).unwrap().root),
            MAX_EXPRESSION_DEPTH
        );
        let errors = compile_with_expected_type(&refused, &signature, &expected).unwrap_err();
        assert_eq!(
            errors[0].kind,
            DiagnosticKind::TooDeep {
                depth: MAX_EXPRESSION_DEPTH + 1
            }
        );
        assert!(
            errors[0]
                .message
                .contains("compiler-added conversions count")
        );
    }

    #[test]
    fn an_empty_map_keeps_equality_and_type_tests_after_decoding() {
        let map =
            DataType::Map(crate::datatype::MapType::new(DataType::INT, DataType::String).unwrap());
        let signature = Signature::new()
            .with_type("Entries", map)
            .with("left", DataType::Variant)
            .with("right", DataType::Variant);
        let bindings = BTreeMap::from([
            ("left".into(), EvalValue::Map(BTreeMap::new())),
            ("right".into(), EvalValue::KeyedMap(vec![])),
        ]);
        assert_eq!(bindings["left"], bindings["right"]);
        for source in [
            "left == right",
            "left is Entries",
            "right is Entries",
            "{} is Entries",
        ] {
            let tree = compile(source, &signature).unwrap();
            assert_eq!(
                eval(&tree, &bindings).unwrap(),
                EvalValue::Bool(true),
                "{source}"
            );
        }
        assert!(compile(r#"{"wrong": "key"} as Entries"#, &signature).is_err());
        let invalid = BTreeMap::from([(
            "left".into(),
            EvalValue::Map(BTreeMap::from([(
                "wrong".into(),
                EvalValue::String("key".into()),
            )])),
        )]);
        assert!(
            eval(
                &compile_ok("left as Entries", &after_is(&signature, "left is Entries")),
                &invalid
            )
            .is_err()
        );
    }

    #[test]
    fn a_package_projection_checks_the_literal_field_not_the_claim() {
        let field = |name: &str| Expr::Index {
            base: Box::new(Expr::Literal(Value::Struct(vec![(
                "a".into(),
                Value::Int(7),
            )]))),
            index: Box::new(Expr::Literal(Value::String(name.into()))),
        };
        let sig = Signature::new().with("v", DataType::Variant);
        assert_eq!(rederive_type(&field("a"), &sig), Some(DataType::INT));
        assert_eq!(rederive_type(&field("absent"), &sig), None);
        let dynamic = Expr::Index {
            base: Box::new(Expr::Path(vec!["v".into()])),
            index: Box::new(Expr::Literal(Value::String("a".into()))),
        };
        assert_eq!(rederive_type(&dynamic, &sig), None);
    }

    #[test]
    fn a_package_checks_a_literal_map_key_bound_without_retyping_the_values() {
        let ty = DataType::Map(MapType::new(DataType::BoundedString(3), DataType::LONG).unwrap());
        let sig = Signature::new()
            .with("n", DataType::LONG)
            .with("m", DataType::string_map(DataType::LONG));
        let claimed = |expr| Expr::As {
            expr: Box::new(expr),
            target: Box::new(NarrowTarget::Type(Box::new(NarrowType::new(ty.clone())))),
        };
        let map = |key: &str, value| Expr::MapLit(vec![(key.into(), value)]);
        let n = Expr::Path(vec!["n".into()]);
        assert_eq!(
            rederive_type(&claimed(map("été", n.clone())), &sig),
            Some(ty.clone())
        );
        assert_eq!(rederive_type(&claimed(map("étés", n)), &sig), None);
        assert_eq!(
            rederive_type(&claimed(map("abc", Expr::Literal(Value::Bool(true)))), &sig),
            None
        );
        assert_eq!(
            rederive_type(&claimed(Expr::Path(vec!["m".into()])), &sig),
            None
        );
    }

    #[test]
    fn an_empty_map_keeps_its_missing_key_fault_after_decoding() {
        for (key, ty) in [
            (EvalValue::Int(1), DataType::INT),
            (EvalValue::String("key".into()), DataType::String),
        ] {
            let signature = Signature::new()
                .with(
                    "entries",
                    DataType::Map(
                        crate::datatype::MapType::new(ty.clone(), DataType::String).unwrap(),
                    ),
                )
                .with("key", ty);
            assert!(compile("entries[key]", &signature).is_err());
            let tree = Tree {
                root: Expr::Index {
                    base: Box::new(Expr::Path(vec!["entries".into()])),
                    index: Box::new(Expr::Path(vec!["key".into()])),
                },
                ty: DataType::String,
            };
            let optional = compile_ok("entries[?key] == null", &signature);
            let before = BTreeMap::from([
                ("entries".into(), EvalValue::KeyedMap(vec![])),
                ("key".into(), key.clone()),
            ]);
            let after = BTreeMap::from([
                ("entries".into(), EvalValue::Map(BTreeMap::new())),
                ("key".into(), key),
            ]);
            let expected = fault(String::from("no such map key"));
            assert_eq!(eval(&tree, &before), Err(expected.clone()));
            assert_eq!(eval(&tree, &after), Err(expected));
            assert_eq!(eval(&optional, &before), Ok(EvalValue::Bool(true)));
            assert_eq!(eval(&optional, &after), Ok(EvalValue::Bool(true)));
        }
        let signature = Signature::new().with("entries", DataType::string_map(DataType::String));
        assert!(compile("entries.key", &signature).is_err());
        let member = Tree {
            root: Expr::Path(vec!["entries".into(), "key".into()]),
            ty: DataType::String,
        };
        let optional = compile_ok("entries.?key == null", &signature);
        for value in [EvalValue::KeyedMap(vec![]), EvalValue::Map(BTreeMap::new())] {
            let bindings = BTreeMap::from([("entries".into(), value)]);
            assert_eq!(
                eval(&member, &bindings),
                Err(fault(String::from("`entries.key` has no member `key`")))
            );
            assert_eq!(eval(&optional, &bindings), Ok(EvalValue::Bool(true)));
        }
    }

    #[test]
    fn a_narrowed_optional_read_stores_the_conversion_and_returns_its_branch() {
        let optional = DataType::structural_union(vec![DataType::String, DataType::Null]).unwrap();
        let signature = Signature::new().with("id", optional.clone());
        let predicate = compile("id is string", &signature).unwrap();
        let scope = signature.narrowed_by(&predicate.root);
        let read = compile("id", &scope).unwrap();
        assert!(matches!(&read.root, Expr::As { .. }), "{:?}", read.root);
        assert_eq!(rederive_type(&read.root, &scope), Some(DataType::String));
        let value = optional.narrow(Value::String("A".into()), None).unwrap();
        let bindings = BTreeMap::from([("id".to_string(), EvalValue::from(value))]);
        assert_eq!(
            eval(&read, &bindings).unwrap(),
            EvalValue::String("A".into())
        );
    }

    #[test]
    fn a_narrowed_case_read_rechecks_the_exact_payload_on_transport() {
        let payload = StructType::new(vec![TypeField::new("code", DataType::INT)]).unwrap();
        let union = TaggedUnionType::new(vec![
            crate::datatype::TaggedCase::new("Exited", payload.clone()).unwrap(),
        ])
        .unwrap();
        let signature = Signature::new().with("data", DataType::TaggedUnion(union));
        let predicate = compile("data is Exited", &signature).unwrap();
        let scope = signature.narrowed_by(&predicate.root);
        let mut read = compile("data", &scope).unwrap();
        assert_eq!(
            rederive_type(&read.root, &scope),
            Some(DataType::Struct(payload))
        );
        let bindings = BTreeMap::from([(
            "data".to_string(),
            EvalValue::TaggedUnion {
                case: "Exited".into(),
                payload: vec![("code".into(), EvalValue::Int(7))],
            },
        )]);
        assert_eq!(
            eval(&read, &bindings).unwrap(),
            EvalValue::Struct(vec![("code".into(), EvalValue::Int(7))])
        );
        let Expr::As { target, .. } = &mut read.root else {
            panic!("the read carries its conversion")
        };
        let NarrowTarget::Case { payload, .. } = target.as_mut() else {
            panic!("a case conversion")
        };
        **payload = DataType::Struct(
            StructType::new(vec![TypeField::new("code", DataType::String)]).unwrap(),
        );
        assert_eq!(
            rederive_type(&read.root, &scope),
            None,
            "a forged payload is not a narrowing fact"
        );
    }

    #[test]
    fn structural_projection_keeps_its_existing_tree_after_a_type_test() {
        let signature = Signature::new()
            .with("data", DataType::Variant)
            .with_type("Object", DataType::string_map(DataType::Variant));
        let predicate = compile("data is Object", &signature).unwrap();
        let scope = signature.narrowed_by(&predicate.root);
        assert!(compile("data[\"value\"]", &scope).is_err());
        let index = compile_ok("data[?\"value\"]", &scope);
        let Expr::Call {
            function: Function::OptionalIndex,
            args,
        } = &index.root
        else {
            panic!("optional index")
        };
        assert!(matches!(args[0], Expr::Path(_)));
        let presence = compile("has(data.value)", &scope).unwrap();
        let Expr::Call { args, .. } = &presence.root else {
            panic!("has")
        };
        assert!(matches!(args[0], Expr::Path(_)));
        let bindings = BTreeMap::from([(
            "data".to_string(),
            EvalValue::Map(BTreeMap::from([(
                "value".to_string(),
                EvalValue::String("A".into()),
            )])),
        )]);
        assert_eq!(
            eval(&index, &bindings).unwrap(),
            EvalValue::String("A".into())
        );
        assert_eq!(eval(&presence, &bindings).unwrap(), EvalValue::Bool(true));
    }

    #[test]
    fn transported_case_narrowing_rederives_the_payload_from_the_source_union() {
        let payload = StructType::new(vec![TypeField::new("code", DataType::INT)]).unwrap();
        let union = TaggedUnionType::new(vec![
            crate::datatype::TaggedCase::new("Exited", payload.clone()).unwrap(),
        ])
        .unwrap();
        let signature = Signature::new().with("data", DataType::TaggedUnion(union));
        for operator in ["is", "as"] {
            let scope = if operator == "as" {
                after_is(&signature, "data is Exited")
            } else {
                signature.clone()
            };
            let mut tree = compile_ok(&format!("data {operator} Exited"), &scope);
            assert_eq!(rederive_type(&tree.root, &signature), Some(tree.ty.clone()));
            let (Expr::Is { target, .. } | Expr::As { target, .. }) = &mut tree.root else {
                unreachable!();
            };
            let NarrowTarget::Case { payload, .. } = target.as_mut() else {
                unreachable!();
            };
            **payload = DataType::Struct(
                StructType::new(vec![TypeField::new("code", DataType::String)]).unwrap(),
            );
            assert_eq!(rederive_type(&tree.root, &signature), None, "{operator}");
        }
    }

    #[test]
    fn a_case_test_preserves_optional_payload_branch_witnesses() {
        let ty = crate::connector::stdlib::process_exit_type().unwrap();
        let signature = Signature::new().with("data", ty);
        let tree = compile("data is Exited", &signature).unwrap();
        let value = crate::connector::stdlib::ProcessExit::Exited {
            exit_code: 0,
            signal: None,
        }
        .into_value();
        let env = BTreeMap::from([(String::from("data"), EvalValue::from(value))]);
        assert_eq!(eval(&tree, &env).unwrap(), EvalValue::Bool(true));
        let as_case = compile_ok("data as Exited", &after_is(&signature, "data is Exited"));
        assert!(eval(&as_case, &env).is_ok());
    }

    #[test]
    fn evaluator_carriage_preserves_value_equality_for_every_family() {
        let struct_a = Value::Struct(alloc::vec![
            (String::from("a"), Value::Int(1)),
            (String::from("b"), Value::Bool(true)),
        ]);
        let struct_b = Value::Struct(alloc::vec![
            (String::from("b"), Value::Bool(true)),
            (String::from("a"), Value::Int(1)),
        ]);
        let keyed_a = Value::KeyedMap(alloc::vec![
            (Value::Int(2), Value::String(String::from("b"))),
            (Value::Int(1), Value::String(String::from("a"))),
        ]);
        let keyed_b = Value::KeyedMap(alloc::vec![
            (Value::Int(1), Value::String(String::from("a"))),
            (Value::Int(2), Value::String(String::from("b"))),
        ]);
        let tagged_a = Value::TaggedUnion(Box::new(crate::value::TaggedUnionValue {
            case: String::from("done"),
            payload: alloc::vec![
                (String::from("code"), Value::Int(0)),
                (String::from("signal"), Value::Null),
            ],
        }));
        let tagged_b = Value::TaggedUnion(Box::new(crate::value::TaggedUnionValue {
            case: String::from("done"),
            payload: alloc::vec![
                (String::from("signal"), Value::Null),
                (String::from("code"), Value::Int(0)),
            ],
        }));
        let values = alloc::vec![
            Value::Bool(true),
            Value::Int(-7),
            Value::Uint(7),
            Value::Double(f64::NAN),
            Value::Double(f64::NAN),
            Value::Double(-0.0),
            Value::Double(0.0),
            Value::String(String::from("text")),
            Value::Bytes(alloc::vec![0, 1]),
            Value::Duration(1),
            Value::Timestamp(crate::time::Timestamp::from_nanoseconds(2)),
            Value::Date(3),
            Value::Time(4),
            Value::TimestampNtz(crate::time::Timestamp::from_nanoseconds(5)),
            Value::Interval {
                months: 1,
                days: 2,
                nanoseconds: 3,
            },
            Value::Uuid([9; 16]),
            Value::Null,
            Value::Array(alloc::vec![Value::Int(1), Value::Int(2)]),
            Value::Map(alloc::collections::BTreeMap::from([(
                String::from("key"),
                Value::Bool(true),
            )])),
            keyed_a,
            keyed_b,
            struct_a,
            struct_b,
            Value::Decimal {
                unscaled: 150,
                scale: 2,
            },
            Value::Enum(String::from("ready")),
            Value::StructuralUnion {
                branch: 1,
                value: Box::new(Value::String(String::from("selected"))),
            },
            tagged_a,
            tagged_b,
        ];

        for value in &values {
            assert_eq!(
                EvalValue::from(value.clone())
                    .into_value()
                    .expect("a materialized value has no payload witness"),
                value.clone()
            );
        }
        for left in &values {
            for right in &values {
                assert_eq!(
                    left == right,
                    EvalValue::from(left.clone()) == EvalValue::from(right.clone()),
                    "equality drifted for {left:?} and {right:?}"
                );
            }
        }
    }

    #[test]
    fn materialized_binding_maps_preserve_nested_values_and_isolate_mutation() {
        let mut values = BTreeMap::new();
        for index in (0..40).rev() {
            values.insert(
                format!("field_{index:02}"),
                Value::Map(BTreeMap::from([
                    (String::from("count"), Value::Int(index)),
                    (
                        String::from("price"),
                        Value::Decimal {
                            unscaled: i128::from(index),
                            scale: 2,
                        },
                    ),
                ])),
            );
        }
        let mut bindings = value_bindings(&values);
        assert_eq!(bindings.len(), values.len());
        assert!(bindings.keys().eq(values.keys()));
        for (name, expected) in &values {
            assert_eq!(bindings[name].clone().into_value().unwrap(), *expected);
        }
        assert_eq!(
            EvalValue::from(Value::Map(values.clone()))
                .into_value()
                .unwrap(),
            Value::Map(values.clone()),
        );
        bindings.insert(String::from("field_00"), EvalValue::Bool(false));
        assert!(matches!(values["field_00"], Value::Map(_)));
    }

    #[test]
    fn map_materialization_never_returns_a_partial_value_with_unresolved_payloads() {
        let first = EvalValue::Payload(PayloadSource::Named(String::from("first")));
        let later = EvalValue::Payload(PayloadSource::Named(String::from("later")));
        let entries = BTreeMap::from([
            (String::from("z"), later),
            (String::from("a"), EvalValue::List(vec![first.clone()])),
            (String::from("0"), EvalValue::Int(7)),
        ]);
        assert_eq!(
            EvalValue::Map(entries).into_value().unwrap_err(),
            first.into_value().unwrap_err(),
        );
    }

    #[test]
    fn a_payload_witness_never_becomes_a_materialized_value() {
        let nested = EvalValue::List(alloc::vec![EvalValue::Payload(PayloadSource::Input)]);
        assert!(
            nested.into_value().is_err(),
            "evaluator state must not enter plans, envelopes, or journals"
        );

        let materialized = Value::Array(alloc::vec![Value::Int(1)]);
        assert_eq!(
            EvalValue::from(materialized.clone())
                .into_value()
                .expect("a core value has no lazy witness"),
            materialized
        );
    }

    #[test]
    fn struct_equality_is_reflexive_even_on_malformed_values() {
        // `Eq`'s contract is unconditional: a duplicate-name struct
        // is refused at every door, but it is REPRESENTABLE — and a
        // representable value must equal itself. Sorted comparison
        // keeps the door refusals AND the contract.
        let duplicated = EvalValue::Struct(alloc::vec![
            (String::from("x"), EvalValue::Int(1)),
            (String::from("x"), EvalValue::Int(2)),
        ]);
        assert_eq!(duplicated, duplicated.clone(), "reflexive");
        assert!(
            values_equal(&duplicated, &duplicated),
            "the expression `==` agrees"
        );
        // Symmetry, on two DIFFERENT malformed spellings.
        let reversed = EvalValue::Struct(alloc::vec![
            (String::from("x"), EvalValue::Int(2)),
            (String::from("x"), EvalValue::Int(1)),
        ]);
        assert_eq!(duplicated == reversed, reversed == duplicated, "symmetric");
        // And the well-formed case still compares by name.
        let ab = EvalValue::Struct(alloc::vec![
            (String::from("a"), EvalValue::Int(1)),
            (String::from("b"), EvalValue::Int(2)),
        ]);
        let ba = EvalValue::Struct(alloc::vec![
            (String::from("b"), EvalValue::Int(2)),
            (String::from("a"), EvalValue::Int(1)),
        ]);
        assert_eq!(ab, ba, "order is presentation");
        assert!(values_equal(&ab, &ba));
    }

    #[test]
    fn keyed_map_equality_stays_total_before_payload_resolution() {
        let unresolved = EvalValue::KeyedMap(alloc::vec![
            (
                EvalValue::Payload(PayloadSource::Input),
                EvalValue::String(String::from("payload")),
            ),
            (EvalValue::Int(1), EvalValue::String(String::from("one"))),
        ]);
        let reordered = EvalValue::KeyedMap(alloc::vec![
            (EvalValue::Int(1), EvalValue::String(String::from("one"))),
            (
                EvalValue::Payload(PayloadSource::Input),
                EvalValue::String(String::from("payload")),
            ),
        ]);
        assert_eq!(unresolved, reordered);
        assert!(values_equal(&unresolved, &reordered));
    }

    fn compile_ok(text: &str, signature: &Signature) -> Tree {
        compile(text, signature).unwrap_or_else(|diagnostics| {
            panic!("expected `{text}` to compile, got {diagnostics:?}")
        })
    }

    // A guarded `as` still validates the carried value at execution. Tests can
    // give that branch a mismatching binding to check its independent defense.
    fn after_is(signature: &Signature, predicate: &str) -> Signature {
        signature.narrowed_by(&compile_ok(predicate, signature).root)
    }

    fn eval_const(text: &str) -> EvalValue {
        let tree = compile_ok(text, &Signature::new());
        eval(&tree, &BTreeMap::new()).unwrap()
    }

    #[test]
    fn optional_variant_map_access_keeps_the_dynamic_type_and_absence_is_null() {
        let signature = Signature::new()
            .with("m", DataType::string_map(DataType::Variant))
            .with("k", DataType::String);
        let tree = compile_ok("m[?k]", &signature);
        assert_eq!(tree.ty, DataType::Variant);
        assert_eq!(
            rederive_type(&tree.root, &signature),
            Some(DataType::Variant)
        );
        let defaulted = compile_ok("(m[?k] as? string).orValue('missing')", &signature);
        for (k, result, shown) in [
            ("id", EvalValue::String("A".into()), "A"),
            ("n", EvalValue::Int(7), "missing"),
            ("absent", EvalValue::Null, "missing"),
        ] {
            let bindings = BTreeMap::from([
                ("k".into(), EvalValue::String(k.into())),
                (
                    "m".into(),
                    EvalValue::Map(BTreeMap::from([
                        ("id".into(), EvalValue::String("A".into())),
                        ("n".into(), EvalValue::Int(7)),
                    ])),
                ),
            ]);
            assert_eq!(eval(&tree, &bindings).unwrap(), result);
            assert_eq!(
                eval(&defaulted, &bindings).unwrap(),
                EvalValue::String(shown.into())
            );
        }
        assert!(
            DataType::Variant.optional().is_err(),
            "a source union cannot repeat null"
        );
    }

    #[test]
    fn a_decoded_optional_result_requires_its_structural_union_witness() {
        let sig = Signature::new()
            .with("s", DataType::String)
            .with("v", DataType::Variant)
            .with("xs", DataType::array(DataType::INT));
        for source in ["xs[?1]", "v as? int", "duration(s)"] {
            let tree = compile_ok(source, &sig);
            assert_eq!(rederive_type(&tree.root, &sig), Some(tree.ty));
            let Expr::As {
                expr: unwrapped, ..
            } = tree.root
            else {
                panic!("{source} lacks its witness")
            };
            assert_eq!(rederive_type(&unwrapped, &sig), None, "{source}");
            assert_eq!(
                rederive_type(&Expr::List(vec![*unwrapped]), &sig),
                None,
                "{source} as an element"
            );
        }
    }

    #[test]
    fn optional_marks_are_adjacent_and_the_default_is_lazy() {
        let signature = Signature::new()
            .with("xs", DataType::array(DataType::INT))
            .with("i", DataType::INT)
            .with("v", DataType::Variant);
        let bindings = BTreeMap::from([
            ("xs".into(), EvalValue::List(vec![EvalValue::Int(7)])),
            ("i".into(), EvalValue::Int(0)),
            ("v".into(), EvalValue::Int(2)),
        ]);
        for (source, result) in [
            ("xs[?i].orValue(1 / i)", EvalValue::Int(7)),
            (
                "(v as? int) == null ? [1] : [2]",
                EvalValue::List(vec![EvalValue::Int(2)]),
            ),
            ("true ? [1] : [2]", EvalValue::List(vec![EvalValue::Int(1)])),
        ] {
            let tree = compile_ok(source, &signature);
            assert_eq!(
                rederive_type(&tree.root, &signature),
                Some(tree.ty.clone()),
                "{source}"
            );
            assert_eq!(eval(&tree, &bindings).unwrap(), result, "{source}");
        }
        for source in ["xs[ ?i]", "v as ? int", "xs.orValue([])", "v.orValue(1)"] {
            assert!(compile(source, &signature).is_err(), "{source}");
        }
        for source in ["xs[?2].orValue(1 / i)", "xs[?1 / i]"] {
            assert!(
                eval(&compile_ok(source, &signature), &bindings).is_err(),
                "{source}"
            );
        }
        // The pinned CEL interpreter does not implement optional values.
        // Its guarded lookup is an independent oracle on the common subset.
        for i in [-1, 0, 1, 2] {
            let oracle = format!("{i} >= 0 && {i} < size([3,4]) ? [3,4][{i}] : -1");
            let cel = cel_interpreter::Program::compile(&oracle)
                .unwrap()
                .execute(&cel_interpreter::Context::default())
                .unwrap();
            assert_eq!(
                eval_const(&format!("[3,4][?{i}].orValue(-1)")),
                oracle_value(cel)
            );
        }
    }

    fn oracle_value(value: cel_interpreter::Value) -> EvalValue {
        use cel_interpreter::objects::Key;
        match value {
            cel_interpreter::Value::Int(value) => EvalValue::Int(value),
            cel_interpreter::Value::UInt(value) => EvalValue::Uint(value),
            cel_interpreter::Value::Float(value) => EvalValue::Double(value),
            cel_interpreter::Value::String(value) => EvalValue::String((*value).clone()),
            cel_interpreter::Value::Bytes(value) => EvalValue::Bytes((*value).clone()),
            cel_interpreter::Value::Bool(value) => EvalValue::Bool(value),
            cel_interpreter::Value::Null => EvalValue::Null,
            cel_interpreter::Value::List(items) => {
                EvalValue::List(items.iter().cloned().map(oracle_value).collect())
            }
            cel_interpreter::Value::Map(map) => EvalValue::Map(
                map.map
                    .iter()
                    .map(|(key, value)| {
                        let Key::String(key) = key else {
                            panic!("the compatible corpus uses string map keys only");
                        };
                        ((*key).as_ref().clone(), oracle_value(value.clone()))
                    })
                    .collect(),
            ),
            cel_interpreter::Value::Function(_, _) => {
                panic!("a function is not a materialized compatible result")
            }
        }
    }

    #[test]
    fn the_cel_compatible_core_matches_the_pinned_oracle() {
        // This table is intentionally source-level and versioned by the exact
        // dev dependency. Rastok-owned syntax and semantics live in the
        // divergence table in docs/spec/expressions.md, not in this oracle.
        let compatible = [
            "null",
            "true",
            "1 + 2 * 3",
            "7 / 2",
            "7 % 3",
            "3u + 4u",
            "1.5 + 0.25",
            "\"a\" + \"b\"",
            "1 < 2 && 2 <= 2",
            "1 in [1, 2]",
            "3 in [1, 2]",
            r#""key" in {"key": "value"}"#,
            r#""value" in {"key": "value"}"#,
            "true ? 1 : 2",
            "[1, 2, 3][1]",
            "{\"a\": 1, \"b\": 2}[\"b\"]",
            "size([1, 2, 3])",
            r#""éclair".contains("cl")"#,
            r#""a界".startsWith("界")"#,
            r#""a界".endsWith("界")"#,
            r#""".contains("")"#,
            r#""abc".startsWith("")"#,
            r#""abc".endsWith("")"#,
        ];
        let context = cel_interpreter::Context::default();
        for source in compatible {
            let oracle = cel_interpreter::Program::compile(source)
                .unwrap_or_else(|error| panic!("oracle rejected {source:?}: {error}"))
                .execute(&context)
                .unwrap_or_else(|error| panic!("oracle failed {source:?}: {error}"));
            assert_eq!(
                eval_const(source),
                oracle_value(oracle),
                "compatible CEL drift for {source:?}"
            );
        }
    }

    #[test]
    fn string_methods_require_one_string_argument_and_no_regex() {
        for source in [
            r#""abc".contains(1)"#,
            r#"1.startsWith("")"#,
            r#""abc".endsWith()"#,
            r#""a".contains("a","b")"#,
        ] {
            assert!(compile(source, &Signature::new()).is_err(), "{source}");
        }
        let errors = compile(r#""abc".matches("abc")"#, &Signature::new()).unwrap_err();
        assert!(
            errors[0]
                .message
                .contains("method call `.matches()` is outside")
        );
    }

    #[test]
    fn literals_and_arithmetic_evaluate() {
        assert_eq!(eval_const("1 + 2 * 3"), EvalValue::Int(7));
        assert_eq!(eval_const("(1 + 2) * 3"), EvalValue::Int(9));
        assert_eq!(eval_const("7 % 3"), EvalValue::Int(1));
        assert_eq!(eval_const("1.5 + 0.25"), EvalValue::Double(1.75));
        assert_eq!(
            eval_const("\"a\" + 'b'"),
            EvalValue::String(String::from("ab"))
        );
        assert_eq!(eval_const("-3"), EvalValue::Int(-3));
        assert_eq!(eval_const("3u + 4u"), EvalValue::Uint(7));
    }

    #[test]
    fn floating_remainder_evaluates_for_each_admitted_width() {
        use crate::datatype::FloatType;

        for width in [
            FloatType::Binary16,
            FloatType::Binary32,
            FloatType::Binary64,
        ] {
            let signature = Signature::new()
                .with("left", DataType::Float(width))
                .with("right", DataType::Float(width));
            let tree = compile_ok("left % right", &signature);
            assert_eq!(tree.ty, DataType::Float(width));
            for (left, right, expected) in [
                (5.5, 2.0, 1.5),
                (-5.5, 2.0, -1.5),
                (5.5, -2.0, 1.5),
                (-5.5, -2.0, -1.5),
                (1.5, 2.0, 1.5),
                (4.0, 2.0, 0.0),
                (-4.0, 2.0, -0.0),
            ] {
                let bindings = BTreeMap::from([
                    (String::from("left"), EvalValue::Double(left)),
                    (String::from("right"), EvalValue::Double(right)),
                ]);
                assert_eq!(
                    eval(&tree, &bindings).unwrap(),
                    EvalValue::Double(expected),
                    "{width:?}: {left} % {right}"
                );
            }
        }
        assert_eq!(eval_const("5.5 % 2.0"), EvalValue::Double(1.5));
    }

    #[test]
    fn floating_remainder_preserves_zero_and_nonfinite_rules() {
        assert_eq!(eval_const("-0.0 % 2.0"), EvalValue::Double(-0.0));
        assert_eq!(eval_const("5.5 % (1.0 / 0.0)"), EvalValue::Double(5.5));
        for source in [
            "5.5 % 0.0",
            "5.5 % -0.0",
            "(1.0 / 0.0) % 2.0",
            "(0.0 / 0.0) % 2.0",
            "2.0 % (0.0 / 0.0)",
        ] {
            assert!(matches!(eval_const(source), EvalValue::Double(value) if value.is_nan()));
        }
    }

    #[test]
    fn ordinary_strings_never_cross_a_physical_line() {
        for source in ["\"left\nright\"", "'left\nright'", "\"left\\\nright\""] {
            let diagnostics = compile(source, &Signature::new()).expect_err(
                "a physical line ending cannot live in an ordinary Rastok expression string",
            );
            assert_eq!(diagnostics.len(), 1, "{source:?}: {diagnostics:?}");
            assert!(
                diagnostics[0].message.contains("physical line")
                    || diagnostics[0].message.contains("cannot continue"),
                "{source:?}: {diagnostics:?}"
            );
        }
        assert_eq!(
            eval_const("\"left\\nright\""),
            EvalValue::String(String::from("left\nright")),
            "the escaped newline remains the ordinary spelling"
        );
    }

    #[test]
    fn comparisons_ternary_and_logic_evaluate() {
        assert_eq!(eval_const("1 < 2 && 2 <= 2"), EvalValue::Bool(true));
        assert_eq!(eval_const("\"a\" != \"b\""), EvalValue::Bool(true));
        assert_eq!(eval_const("true ? 1 : 2"), EvalValue::Int(1));
        assert_eq!(eval_const("null == null"), EvalValue::Bool(true));
        assert_eq!(eval_const("1 == \"1\""), EvalValue::Bool(false));
        assert_eq!(eval_const("!false || false"), EvalValue::Bool(true));
    }

    /// The expression `==` OPERATOR keeps IEEE semantics — `values_equal`,
    /// not the structural `PartialEq` (which compares canonical bits
    /// so plans stay equal to themselves across the byte trip). The
    /// two equalities answer different questions and must not bleed
    /// into each other.
    #[test]
    fn the_expression_operator_keeps_ieee_while_structure_keeps_bits() {
        // IEEE, through the operator: NaN never equals itself, and
        // the two zeros are numerically one.
        assert_eq!(eval_const("0.0 / 0.0 == 0.0 / 0.0"), EvalValue::Bool(false));
        assert_eq!(eval_const("-0.0 == 0.0"), EvalValue::Bool(true));
        // Bits, through the structure: NaN is ONE value, the zeros
        // are TWO.
        assert_eq!(eval_const("0.0 / 0.0"), eval_const("0.0 / 0.0"));
        assert_ne!(eval_const("-0.0"), eval_const("0.0"));
    }

    #[test]
    fn logic_short_circuits() {
        // The right side would divide by zero; short-circuit skips it.
        assert_eq!(eval_const("false && 1 / 0 == 0"), EvalValue::Bool(false));
        assert_eq!(eval_const("true || 1 / 0 == 0"), EvalValue::Bool(true));
    }

    #[test]
    fn value_errors_are_values_not_panics() {
        let tree = compile_ok("1 / 0", &Signature::new());
        assert_eq!(
            eval(&tree, &BTreeMap::new()).unwrap_err().message,
            "division by zero"
        );
        let overflow = compile_ok("9223372036854775807 + 1", &Signature::new());
        assert_eq!(
            eval(&overflow, &BTreeMap::new()).unwrap_err().message,
            "integer overflow"
        );
    }

    #[test]
    fn runtime_faults_describe_kinds_without_formatting_values() {
        let sentinel = "classified-value-must-not-escape";
        let tree = Tree {
            root: Expr::Index {
                base: Box::new(Expr::Literal(Value::Map(BTreeMap::new()))),
                index: Box::new(Expr::Literal(Value::String(String::from(sentinel)))),
            },
            ty: DataType::Variant,
        };
        let message = eval(&tree, &BTreeMap::new())
            .expect_err("the missing map key faults")
            .message;
        assert_eq!(message, "no such map key");
        assert!(!message.contains(sentinel));
    }

    #[test]
    fn paths_resolve_through_bindings() {
        let signature = Signature::new()
            .with("data", customer_type())
            .with("session.key", DataType::String);
        let tree = compile_ok("data.name != \"\" && session.key == \"s-1\"", &signature);
        assert_eq!(tree.ty, DataType::Bool);
        let mut data = BTreeMap::new();
        data.insert(String::from("id"), EvalValue::Int(7));
        data.insert(
            String::from("name"),
            EvalValue::String(String::from("hello")),
        );
        let mut bindings = BTreeMap::new();
        bindings.insert(String::from("data"), EvalValue::Map(data));
        bindings.insert(
            String::from("session.key"),
            EvalValue::String(String::from("s-1")),
        );
        assert_eq!(eval(&tree, &bindings).unwrap(), EvalValue::Bool(true));
    }

    fn customer_type() -> DataType {
        DataType::Struct(
            crate::datatype::StructType::new(alloc::vec![
                crate::datatype::TypeField::new("id", DataType::INT),
                crate::datatype::TypeField::new("name", DataType::String),
            ])
            .expect("two unique fields"),
        )
    }

    #[test]
    fn variant_narrowing_is_checked_and_flow_sensitive() {
        let customer = customer_type();
        let signature = Signature::new()
            .with("data", DataType::Variant)
            .with_type("Customer", customer.clone());
        let predicate = compile_ok("data is Customer && data.id > 0", &signature);
        assert_eq!(predicate.ty, DataType::Bool);

        let value = EvalValue::Struct(alloc::vec![
            (String::from("name"), EvalValue::String(String::from("Ada"))),
            (String::from("id"), EvalValue::Int(37)),
        ]);
        let bindings = BTreeMap::from([(String::from("data"), value.clone())]);
        assert_eq!(
            eval(&predicate, &bindings).expect("the struct matches"),
            EvalValue::Bool(true)
        );

        let converted = compile_ok(
            "data as Customer",
            &after_is(&signature, "data is Customer"),
        );
        assert_eq!(converted.ty, customer);
        assert_eq!(
            eval(&converted, &bindings).expect("the checked conversion succeeds"),
            value
        );

        let wrong = BTreeMap::from([(
            String::from("data"),
            EvalValue::Struct(alloc::vec![(
                String::from("name"),
                EvalValue::String(String::from("Ada")),
            )]),
        )]);
        assert_eq!(
            eval(&predicate, &wrong).expect("an ordinary mismatch is false"),
            EvalValue::Bool(false)
        );
        assert!(matches!(
            eval(&converted, &wrong)
                .expect_err("`as` must refuse the mismatch")
                .kind,
            ErrorKind::Narrowing(NarrowingFailure::NoMatch { .. })
        ));

        let nested_data = DataType::Struct(
            crate::datatype::StructType::new(alloc::vec![crate::datatype::TypeField::new(
                "customer",
                DataType::Variant,
            )])
            .expect("one field"),
        );
        let nested_signature = Signature::new()
            .with("data", nested_data)
            .with_type("Customer", customer.clone());
        let nested = compile_ok(
            "data.customer is Customer && data.customer.id > 0",
            &nested_signature,
        );
        let nested_value = EvalValue::Struct(alloc::vec![(String::from("customer"), value,)]);
        assert_eq!(
            eval(
                &nested,
                &BTreeMap::from([(String::from("data"), nested_value)])
            )
            .expect("a fact about a dotted path types its descendants"),
            EvalValue::Bool(true)
        );
    }

    #[test]
    fn variant_structure_requires_explicit_narrowing() {
        let signature = Signature::new()
            .with("data", DataType::Variant)
            .with_type("Customer", customer_type());
        for source in ["data.name", "data['name']"] {
            let diagnostics = compile(source, &signature)
                .expect_err("dynamic structure cannot be inspected without a type");
            assert_eq!(diagnostics.len(), 1, "{source}: {diagnostics:?}");
            assert!(
                diagnostics[0].message.contains("narrow"),
                "{source}: {diagnostics:?}"
            );
        }
        assert!(
            compile("data is Customer && data.name != ''", &signature).is_ok(),
            "a positive type fact makes the member statically visible"
        );
    }

    #[test]
    fn decimal_narrowing_uses_the_declared_scale_in_expressions() {
        let money = DataType::Decimal(
            crate::datatype::DecimalType::new(10, 2).expect("a fixed decimal type"),
        );
        let signature = Signature::new()
            .with("data", DataType::Variant)
            .with_type("Money", money.clone());
        let converted = compile_ok("data as Money", &after_is(&signature, "data is Money"));
        let (document_decimal, consumed) =
            crate::json::parse_schema_value("5.50").expect("an exact declared JSON number");
        assert_eq!(consumed, 4);

        for (source, expected) in [
            (
                EvalValue::Int(5),
                EvalValue::Decimal {
                    unscaled: 500,
                    scale: 2,
                },
            ),
            (
                EvalValue::from(document_decimal),
                EvalValue::Decimal {
                    unscaled: 550,
                    scale: 2,
                },
            ),
            (
                EvalValue::Decimal {
                    unscaled: 550,
                    scale: 2,
                },
                EvalValue::Decimal {
                    unscaled: 550,
                    scale: 2,
                },
            ),
        ] {
            assert_eq!(
                eval(
                    &converted,
                    &BTreeMap::from([(String::from("data"), source)])
                )
                .expect("the exact value rescales without rounding"),
                expected
            );
        }

        let constructor = compile_ok("decimal(\"5.50\") as Money", &signature);
        assert_eq!(
            eval(&constructor, &BTreeMap::new())
                .expect("the declared-scale constructor already matches Money"),
            EvalValue::Decimal {
                unscaled: 550,
                scale: 2,
            }
        );

        let inexact = BTreeMap::from([(
            String::from("data"),
            EvalValue::Decimal {
                unscaled: 551,
                scale: 3,
            },
        )]);
        assert!(matches!(
            eval(&converted, &inexact)
                .expect_err("a non-zero discarded digit must refuse")
                .kind,
            ErrorKind::Narrowing(NarrowingFailure::NoMatch { .. })
        ));
    }

    #[test]
    fn typed_integer_to_decimal_conversion_is_exact_and_bounded() {
        let price = DataType::Decimal(crate::datatype::DecimalType::new(3, 2).unwrap());
        for (ty, seven, too_large) in [
            (DataType::INT, EvalValue::Int(7), EvalValue::Int(10)),
            (DataType::LONG, EvalValue::Int(7), EvalValue::Int(10)),
            (DataType::UINT, EvalValue::Uint(7), EvalValue::Uint(10)),
            (
                DataType::Number,
                EvalValue::Decimal {
                    unscaled: 7,
                    scale: 0,
                },
                EvalValue::Decimal {
                    unscaled: 10,
                    scale: 0,
                },
            ),
        ] {
            let signature = Signature::new()
                .with("data", ty)
                .with_type("Price", price.clone());
            let guarded = after_is(&signature, "data is Price");
            let converted = compile_ok("data as Price", &guarded);
            let predicate = compile_ok("data is Price", &signature);
            let values = BTreeMap::from([(String::from("data"), seven)]);
            assert_eq!(
                eval(&converted, &values).unwrap(),
                EvalValue::Decimal {
                    unscaled: 700,
                    scale: 2
                }
            );
            assert_eq!(eval(&predicate, &values).unwrap(), EvalValue::Bool(true));
            let values = BTreeMap::from([(String::from("data"), too_large)]);
            assert!(matches!(
                eval(&converted, &values).unwrap_err().kind,
                ErrorKind::Narrowing(NarrowingFailure::NoMatch { .. })
            ));
            assert_eq!(eval(&predicate, &values).unwrap(), EvalValue::Bool(false));
            for operator in ["+", "*", ">="] {
                assert!(
                    compile(
                        &format!("(data as Price) {operator} (data as Price)"),
                        &guarded,
                    )
                    .is_err()
                );
            }
        }
    }

    #[test]
    fn structural_and_tagged_unions_use_the_same_narrowing_path() {
        let structural = DataType::structural_union(alloc::vec![DataType::String, DataType::INT])
            .expect("string and int are disjoint");
        let structural_signature = Signature::new()
            .with("data", DataType::Variant)
            .with_type("Payload", structural.clone());
        let structural_tree = compile_ok(
            "data as Payload",
            &after_is(&structural_signature, "data is Payload"),
        );
        let structural_value = eval(
            &structural_tree,
            &BTreeMap::from([(
                String::from("data"),
                EvalValue::String(String::from("hello")),
            )]),
        )
        .expect("exactly one structural branch matches");
        let predicate = compile_ok(
            "data is string && size(data) == 5",
            &Signature::new().with("data", structural.clone()),
        );
        let wrapped = structural
            .narrow(Value::String(String::from("hello")), None)
            .expect("one branch matches");
        assert_eq!(
            eval(
                &predicate,
                &BTreeMap::from([(String::from("data"), EvalValue::from(wrapped))])
            )
            .expect("the selected structural value is visible after `is`"),
            EvalValue::Bool(true)
        );
        let EvalValue::StructuralUnion { branch, value } = structural_value else {
            panic!("narrowing records the selected structural branch");
        };
        let DataType::StructuralUnion(branches) = structural else {
            panic!("the target is a structural union");
        };
        assert_eq!(
            branches.branches()[usize::from(branch)],
            DataType::String,
            "the index addresses canonical branch order"
        );
        assert_eq!(*value, EvalValue::String(String::from("hello")));

        let exited_payload =
            crate::datatype::StructType::new(alloc::vec![crate::datatype::TypeField::new(
                "exit_code",
                DataType::INT
            ),])
            .expect("one field");
        let failed_payload =
            crate::datatype::StructType::new(alloc::vec![crate::datatype::TypeField::new(
                "reason",
                DataType::String
            ),])
            .expect("one field");
        let exit_type = DataType::TaggedUnion(
            crate::datatype::TaggedUnionType::new(alloc::vec![
                crate::datatype::TaggedCase::new("Exited", exited_payload).expect("a named case"),
                crate::datatype::TaggedCase::new("Failed", failed_payload).expect("a named case"),
            ])
            .expect("two tagged cases"),
        );
        let exit_signature = Signature::new().with("data", exit_type);
        let exit_guard = compile_ok("data is Exited && data.exit_code == 0", &exit_signature);
        let exit_value = EvalValue::TaggedUnion {
            case: String::from("Exited"),
            payload: alloc::vec![(String::from("exit_code"), EvalValue::Int(0))],
        };
        assert_eq!(
            eval(
                &exit_guard,
                &BTreeMap::from([(String::from("data"), exit_value)])
            )
            .expect("the selected case exposes its payload on the true branch"),
            EvalValue::Bool(true)
        );
        assert_eq!(
            eval(
                &exit_guard,
                &BTreeMap::from([(
                    String::from("data"),
                    EvalValue::TaggedUnion {
                        case: String::from("Exited"),
                        payload: alloc::vec![],
                    },
                )])
            )
            .expect("a malformed case payload is an ordinary failed predicate"),
            EvalValue::Bool(false)
        );

        let exited = compile_ok(
            "data as Exited",
            &after_is(&exit_signature, "data is Exited"),
        );
        let failed_value = EvalValue::TaggedUnion {
            case: String::from("Failed"),
            payload: alloc::vec![(
                String::from("reason"),
                EvalValue::String(String::from("boom")),
            )],
        };
        assert!(matches!(
            eval(
                &exited,
                &BTreeMap::from([(String::from("data"), failed_value)])
            )
            .expect_err("a different tagged case cannot pass `as Exited`")
            .kind,
            ErrorKind::Narrowing(NarrowingFailure::CaseMismatch { expected, found })
                if expected == "Exited" && found == "Failed"
        ));
    }

    #[test]
    fn an_external_discriminator_tags_a_variant_before_use() {
        let payload = crate::datatype::StructType::new(alloc::vec![
            crate::datatype::TypeField::new("kind", DataType::String),
            crate::datatype::TypeField::new("id", DataType::INT),
        ])
        .expect("two fields");
        let event = DataType::TaggedUnion(
            crate::datatype::TaggedUnionType::new(alloc::vec![
                crate::datatype::TaggedCase::new("Customer", payload).expect("a named case"),
            ])
            .expect("one tagged case"),
        );
        let discriminator =
            Discriminator::new("kind", BTreeMap::new()).expect("the field name is non-empty");
        let signature = Signature::new()
            .with("data", DataType::Variant)
            .with_discriminated_type("Event", event, discriminator)
            .expect("the mapping only names declared cases");
        let tree = compile_ok("data as Event", &after_is(&signature, "data is Event"));
        let result = eval(
            &tree,
            &BTreeMap::from([(
                String::from("data"),
                EvalValue::Struct(alloc::vec![
                    (
                        String::from("kind"),
                        EvalValue::String(String::from("Customer")),
                    ),
                    (String::from("id"), EvalValue::Int(7)),
                ]),
            )]),
        )
        .expect("the declared discriminator selects the case");
        assert!(matches!(
            result,
            EvalValue::TaggedUnion { case, .. } if case == "Customer"
        ));

        let predicate = compile_ok("data is Event", &signature);
        assert_eq!(
            eval(
                &predicate,
                &BTreeMap::from([(
                    String::from("data"),
                    EvalValue::Struct(alloc::vec![
                        (
                            String::from("kind"),
                            EvalValue::String(String::from("Unknown")),
                        ),
                        (String::from("id"), EvalValue::Int(7)),
                    ]),
                )])
            )
            .expect("an unknown external discriminant is an ordinary failed predicate"),
            EvalValue::Bool(false)
        );

        // A missing discriminator configuration is a fault of `is`, not
        // an ordinary non-match that the optional assertion could hide.
        let plain = Signature::new()
            .with("data", DataType::Variant)
            .with_type("Event", tree.ty.clone());
        let untagged = BTreeMap::from([("data".into(), EvalValue::Struct(vec![]))]);
        for op in ["is", "as?"] {
            let read = compile_ok(&format!("data {op} Event"), &plain);
            assert!(matches!(
                eval(&read, &untagged).unwrap_err().kind,
                ErrorKind::Narrowing(NarrowingFailure::DiscriminatorRequired)
            ));
        }

        let invalid = Discriminator::new(
            "kind",
            BTreeMap::from([(String::from("external"), String::from("Missing"))]),
        )
        .expect("the mapping is syntactically valid");
        assert!(matches!(
            Signature::new().with_discriminated_type(
                "Event",
                tree.ty.clone(),
                invalid,
            ),
            Err(NarrowTypeError::UnknownMappedCase(case)) if case == "Missing"
        ));
    }

    #[test]
    fn unknown_names_fail_at_compile_time() {
        let diagnostics = compile("mystery + 1", &Signature::new()).unwrap_err();
        assert!(diagnostics[0].message.contains("not a visible name"));
        let typed = compile(
            "session.key + 1",
            &Signature::new().with("session.key", DataType::String),
        );
        assert!(typed.is_err(), "string + int must not type-check");
    }

    #[test]
    fn collections_index_and_size() {
        assert_eq!(eval_const("[1, 2, 3][1]"), EvalValue::Int(2));
        assert_eq!(eval_const("{'a': 1, 'b': 2}['b']"), EvalValue::Int(2));
        assert_eq!(eval_const("size([1, 2, 3])"), EvalValue::Int(3));
        assert_eq!(eval_const("size(\"héllo\")"), EvalValue::Int(5));
        assert_eq!(eval_const("size({'a': 1})"), EvalValue::Int(1));
    }

    #[test]
    fn has_checks_presence_without_reading_a_missing_member() {
        let signature = Signature::new().with("data", DataType::string_map(DataType::Variant));
        let tree = compile_ok("has(data.usage)", &signature);
        for (object, present) in [
            (BTreeMap::new(), false),
            (
                BTreeMap::from([(String::from("usage"), EvalValue::Null)]),
                true,
            ),
            (
                BTreeMap::from([(String::from("usage"), EvalValue::Int(0))]),
                true,
            ),
        ] {
            let bindings = BTreeMap::from([(String::from("data"), EvalValue::Map(object))]);
            assert_eq!(eval(&tree, &bindings).unwrap(), EvalValue::Bool(present));
        }
        assert_eq!(tree.ty, DataType::Bool);
    }

    #[test]
    fn has_is_a_selector_not_an_optional_access_or_type_test() {
        let signature = Signature::new().with("data", DataType::string_map(DataType::Variant));
        for source in [
            "has()",
            "has(data)",
            "has(data.usage, data.other)",
            "has(data['usage'])",
            "has(1 + 2)",
        ] {
            let errors = compile(source, &signature).unwrap_err();
            assert!(
                errors[0].message.contains("dotted member selector"),
                "{errors:?}"
            );
            assert_eq!(
                errors[0].range,
                0..3,
                "name the restricted call, not end-of-input"
            );
        }
        for ty in [
            DataType::Variant,
            DataType::String,
            DataType::INT,
            DataType::array(DataType::String),
        ] {
            let errors =
                compile("has(data.usage)", &Signature::new().with("data", ty)).unwrap_err();
            assert!(errors[0].message.contains("resolved object"), "{errors:?}");
        }
        assert!(compile("has(data.usage) && data.usage is int", &signature).is_err());
        let guarded = compile_ok("has(data.usage) && data.?usage is int", &signature);
        for value in [
            EvalValue::Null,
            EvalValue::String(String::from("not tokens")),
        ] {
            let data = EvalValue::Map(BTreeMap::from([(String::from("usage"), value)]));
            assert_eq!(
                eval(&guarded, &BTreeMap::from([(String::from("data"), data)])).unwrap(),
                EvalValue::Bool(false)
            );
        }
        assert_eq!(
            eval(
                &guarded,
                &BTreeMap::from([(String::from("data"), EvalValue::Map(BTreeMap::new()))])
            )
            .unwrap(),
            EvalValue::Bool(false)
        );
    }

    #[test]
    fn has_keeps_receiver_errors_and_rechecks_internal_arguments() {
        let signature = Signature::new().with(
            "data",
            DataType::string_map(DataType::string_map(DataType::Variant)),
        );
        assert!(compile("has(data.usage.tokens)", &signature).is_err());
        let tree = Tree {
            root: Expr::Call {
                function: Function::Has,
                args: vec![
                    Expr::Path(vec!["data".into(), "usage".into()]),
                    Expr::Literal(Value::String("tokens".into())),
                ],
            },
            ty: DataType::Bool,
        };
        let bindings = BTreeMap::from([(String::from("data"), EvalValue::Map(BTreeMap::new()))]);
        assert!(
            eval(&tree, &bindings).is_err(),
            "an absent parent is not an absent final member"
        );
        for args in [
            vec![],
            vec![Expr::Path(vec![String::from("data")])],
            vec![
                Expr::Path(vec![String::from("data")]),
                Expr::Path(vec![String::from("key")]),
            ],
            vec![
                Expr::Literal(Value::Int(3)),
                Expr::Literal(Value::String(String::from("usage"))),
            ],
        ] {
            assert!(
                check(
                    &Expr::Call {
                        function: Function::Has,
                        args
                    },
                    &signature,
                    Some("")
                )
                .is_err()
            );
        }
    }

    #[test]
    fn resolved_struct_projections_do_not_extend_source_indexing() {
        let structure = DataType::Struct(
            crate::datatype::StructType::new(vec![crate::datatype::TypeField::new(
                "name",
                DataType::String,
            )])
            .unwrap(),
        );
        let signature = Signature::new()
            .with("data", structure)
            .with("key", DataType::String);
        let projection = |index| Expr::Index {
            base: Box::new(Expr::Path(vec![String::from("data")])),
            index: Box::new(index),
        };
        let named = projection(Expr::Literal(Value::String(String::from("name"))));
        assert_eq!(rederive_type(&named, &signature), Some(DataType::String));
        assert!(compile(r#"data["name"]"#, &signature).is_err());
        assert_eq!(
            rederive_type(
                &projection(Expr::Literal(Value::String(String::from("missing")))),
                &signature
            ),
            None
        );
        assert_eq!(
            rederive_type(
                &projection(Expr::Path(vec![String::from("key")])),
                &signature
            ),
            None
        );
    }

    #[test]
    fn has_on_typed_maps_matches_the_pinned_cel_presence_oracle() {
        let signature = Signature::new().with("data", DataType::string_map(DataType::Variant));
        for (entries, expected) in [
            (BTreeMap::new(), false),
            (BTreeMap::from([(String::from("usage"), Value::Null)]), true),
        ] {
            let bindings = BTreeMap::from([(
                String::from("data"),
                EvalValue::from(Value::Map(entries.clone())),
            )]);
            let mut context = cel_interpreter::Context::default();
            context
                .add_variable(
                    "data",
                    entries
                        .into_keys()
                        .map(|name| (name, ()))
                        .collect::<BTreeMap<_, _>>(),
                )
                .unwrap();
            let oracle = cel_interpreter::Program::compile("has(data.usage)")
                .unwrap()
                .execute(&context)
                .unwrap();
            let actual = eval(&compile_ok("has(data.usage)", &signature), &bindings).unwrap();
            assert_eq!(actual, EvalValue::Bool(expected));
            assert_eq!(actual, oracle_value(oracle));
        }
    }

    #[test]
    fn duration_components_keep_exact_nanoseconds_in_every_unit() {
        for (left, right) in [
            ("4.1s", "4100ms"),
            ("4.1ms", "4100us"),
            ("1m4.1s", "64100ms"),
            ("-1h2.5m4.1ms", "-3750004100000ns"),
            ("0.001us", "1.00000000000000000000ns"),
            (".00000000005m", "3ns"),
            ("0.000000000005h", "18ns"),
            ("9223372036s854.775807ms", "9223372036854775807ns"),
            ("-9223372036s854.775808ms", "-9223372036854775808ns"),
        ] {
            assert_eq!(
                eval_const(&format!(r#"duration("{left}") == duration("{right}")"#)),
                EvalValue::Bool(true),
                "{left} must equal {right}"
            );
        }
    }

    #[test]
    fn duration_components_never_round_or_saturate_at_execution() {
        let dynamic = compile(
            "duration(x) == null",
            &Signature::new().with("x", DataType::String),
        )
        .unwrap();
        for spelling in ["0.1ns", "0.0000001ms", "1s0.5ns0.5ns", ".000000000001m"] {
            let input = BTreeMap::from([("x".into(), EvalValue::String(spelling.into()))]);
            assert_eq!(
                eval(&dynamic, &input).unwrap(),
                EvalValue::Bool(true),
                "{spelling}"
            );
            let errors =
                compile(&format!(r#"duration("{spelling}")"#), &Signature::new()).unwrap_err();
            assert!(
                errors[0].message.contains("whole nanoseconds"),
                "{spelling}: {errors:?}"
            );
        }
        for spelling in [
            "9223372036854775808ns",
            "-9223372036854775809ns",
            "1.2.3s",
            ".s",
        ] {
            let input = BTreeMap::from([("x".into(), EvalValue::String(spelling.into()))]);
            assert_eq!(
                eval(&dynamic, &input).unwrap(),
                EvalValue::Bool(true),
                "{spelling}"
            );
        }
    }

    #[test]
    fn durations_follow_the_go_format() {
        assert_eq!(
            eval_const("duration(\"2h\")"),
            EvalValue::Duration(7_200_000_000_000)
        );
        assert_eq!(
            eval_const("duration(\"2h30m\")"),
            EvalValue::Duration(9_000_000_000_000)
        );
        assert_eq!(
            eval_const("duration(\"1.5s\")"),
            EvalValue::Duration(1_500_000_000)
        );
        assert_eq!(
            eval_const("duration(\"-10ms\")"),
            EvalValue::Duration(-10_000_000)
        );
        assert_eq!(
            eval_const("duration(\"1h\") + duration(\"30m\")"),
            EvalValue::Duration(5_400_000_000_000)
        );
        for source in ["duration(\"2d\")", "duration(\"5min\")"] {
            let diagnostics = compile(source, &Signature::new()).unwrap_err();
            assert!(
                diagnostics[0].message.contains("valid duration"),
                "{diagnostics:?}"
            );
        }
    }

    #[test]
    fn civil_timestamp_parsing_and_arithmetic_are_not_limited_to_epoch_nanoseconds() {
        use crate::time::Timestamp;
        for (source, seconds, nanoseconds) in [
            ("0001-01-01T00:00:00Z", -62_135_596_800, 0),
            ("1600-01-01T00:00:00Z", -11_676_096_000, 0),
            ("1969-12-31T23:59:59.999999999Z", -1, 999_999_999),
            (
                "9999-12-31T23:59:59.999999999Z",
                253_402_300_799,
                999_999_999,
            ),
        ] {
            assert_eq!(
                eval_const(&format!("timestamp(\"{source}\")")),
                EvalValue::Timestamp(Timestamp::try_new(seconds, nanoseconds).unwrap())
            );
        }
        assert_eq!(
            eval_const("timestamp(\"9999-12-31T23:59:59Z\") + duration(\"1s\")"),
            EvalValue::Timestamp(Timestamp::try_new(253_402_300_800, 0).unwrap())
        );
        assert_eq!(
            eval_const("timestamp(\"1600-01-01T00:00:00Z\") - duration(\"1ns\")"),
            EvalValue::Timestamp(Timestamp::try_new(-11_676_096_001, 999_999_999).unwrap())
        );
        let too_wide = compile_ok(
            "timestamp(\"9999-12-31T00:00:00Z\") - timestamp(\"0001-01-01T00:00:00Z\")",
            &Signature::new(),
        );
        assert!(
            eval(&too_wide, &BTreeMap::new()).is_err(),
            "the civil domain is wide, the duration domain is not"
        );
    }

    #[test]
    fn timestamps_are_utc_rfc3339() {
        assert_eq!(
            eval_const("timestamp(\"1970-01-01T00:00:00Z\")"),
            EvalValue::Timestamp(crate::time::Timestamp::from_nanoseconds(0))
        );
        assert_eq!(
            eval_const("timestamp(\"2026-01-05T00:00:00Z\")"),
            EvalValue::Timestamp(crate::time::Timestamp::from_nanoseconds(
                1_767_571_200_000_000_000
            ))
        );
        assert_eq!(
            eval_const("timestamp(\"2026-01-05T01:00:00Z\") - timestamp(\"2026-01-05T00:00:00Z\")"),
            EvalValue::Duration(3_600_000_000_000)
        );
        let offset = compile(
            "timestamp(\"2026-01-05T00:00:00+01:00\")",
            &Signature::new(),
        )
        .unwrap_err();
        assert!(
            offset[0].message.contains("valid UTC timestamp"),
            "{offset:?}"
        );
    }

    #[test]
    fn array_membership_tests_elements_and_binds_like_a_comparison() {
        for (source, expected) in [
            ("2 in [1, 2, 2] && true", true),
            ("1 + 2 in [2, 3]", true),
            ("2 in [1] ? false : true", true),
            ("2 in []", false),
            ("[2] in [[1], [2]]", true),
        ] {
            assert_eq!(eval_const(source), EvalValue::Bool(expected), "{source}");
        }
    }

    #[test]
    fn map_membership_tests_keys_not_values() {
        for (source, expected) in [
            (r#""x" in {"x": false}"#, true),
            (r#""value" in {"key": "value"}"#, false),
            (r#""x" in {:}"#, false),
        ] {
            assert_eq!(eval_const(source), EvalValue::Bool(expected), "{source}");
        }
    }

    #[test]
    fn membership_reads_compact_bytes_and_non_string_keys() {
        let sig = Signature::new()
            .with("item", DataType::Variant)
            .with("set", DataType::Variant);
        let tree = compile_ok("item in set", &sig);
        for (set, yes) in [
            (EvalValue::Bytes(vec![3, 7]), true),
            (
                EvalValue::KeyedMap(vec![(EvalValue::Int(7), EvalValue::Null)]),
                true,
            ),
            (
                EvalValue::KeyedMap(vec![(EvalValue::Int(3), EvalValue::Int(7))]),
                false,
            ),
        ] {
            let bindings =
                BTreeMap::from([("item".into(), EvalValue::Int(7)), ("set".into(), set)]);
            assert_eq!(eval(&tree, &bindings).unwrap(), EvalValue::Bool(yes));
        }
    }

    #[test]
    fn membership_refuses_incompatible_operands_before_execution() {
        for (source, left, right) in [
            (r#""x" in [1, 2]"#, "string", "array<int>"),
            (r#"1 in {"x": 1}"#, "int", "map<string,int>"),
            (r#""x" in "xx""#, "string", "string"),
        ] {
            let e = compile(source, &Signature::new()).unwrap_err();
            assert!(
                e[0].message.contains("`in`")
                    && e[0].message.contains(left)
                    && e[0].message.contains(right),
                "{source}: {e:?}"
            );
        }
    }

    #[test]
    fn a_refused_membership_points_only_to_its_operands_and_operator() {
        let signature = Signature::new().with("names", DataType::array(DataType::String));
        for (source, refused) in [
            (
                r#""été" in names && (1 + 2 in names || false)"#,
                "1 + 2 in names",
            ),
            (
                r#"true && ("x" in [1, 2]) && "x" in names"#,
                r#""x" in [1, 2]"#,
            ),
        ] {
            let errors = compile(source, &signature).unwrap_err();
            assert_eq!(errors.len(), 1);
            assert!(errors[0].message.contains("`in` does not accept"));
            assert_eq!(&source[errors[0].range.clone()], refused);
        }
    }

    #[test]
    fn the_guard_rails_refuse_explicitly() {
        let cases: &[(&str, &str)] = &[
            ("data.?text", "needs a nullable struct"),
            ("items.map(i, i * 2)", "outside this build's subset"),
            ("has(data)", "dotted member selector"),
            ("items.exists(i, i > 0)", "outside this build's subset"),
        ];
        let signature = Signature::new()
            .with("data", customer_type())
            .with("items", DataType::array(DataType::INT));
        for (text, needle) in cases {
            let diagnostics = compile(text, &signature).unwrap_err();
            assert!(
                diagnostics[0].message.contains(needle),
                "`{text}` → {diagnostics:?}"
            );
        }
    }

    #[test]
    fn now_is_an_explicit_context_function() {
        let signature = Signature::new().with("now", DataType::TIMESTAMP);
        let tree = compile("now()", &signature).expect("the handler context supplies time");
        assert_eq!(tree.root, Expr::Path(vec![String::from("now")]));
        let bindings = BTreeMap::from([(
            String::from("now"),
            EvalValue::Timestamp(crate::time::Timestamp::from_nanoseconds(1_234_567_890)),
        )]);
        assert_eq!(
            eval(&tree, &bindings).expect("the injected instant evaluates"),
            EvalValue::Timestamp(crate::time::Timestamp::from_nanoseconds(1_234_567_890))
        );

        for (text, needle) in [("now", "write `now()`"), ("now(1)", "takes no arguments")] {
            let diagnostics = compile(text, &signature).expect_err("the spelling is invalid");
            assert!(diagnostics[0].message.contains(needle), "{diagnostics:?}");
        }
        let diagnostics = compile("now()", &Signature::new())
            .expect_err("a plan-time expression has no logical instant");
        assert!(
            diagnostics[0]
                .message
                .contains("`now` is not a visible name")
        );
    }

    #[test]
    fn boot_references_reuse_expression_lexing_but_never_become_calls() {
        let environment = parse_boot_reference("env( /* trivia */ 'SERVICE_URL' )")
            .unwrap_or_else(|diagnostics| panic!("env boot reference: {diagnostics:?}"))
            .expect("one boot reference");
        let secret = parse_boot_reference("secret(\"providers/openai/token\")")
            .unwrap_or_else(|diagnostics| panic!("secret boot reference: {diagnostics:?}"))
            .expect("one boot reference");
        assert!(matches!(
            environment,
            crate::deployment::BootReference::Environment(ref name)
                if name.as_str() == "SERVICE_URL"
        ));
        assert!(matches!(
            secret,
            crate::deployment::BootReference::Secret(ref reference)
                if reference.as_str() == "providers/openai/token"
        ));
        let tree = boot_reference_tree(&secret, DataType::String);
        assert_eq!(boot_reference(&tree.root), Ok(Some(secret)));
        assert!(parse_boot_reference("secret(\"token\") + \"leak\"").is_err());
        assert_eq!(parse_boot_reference("size(data)"), Ok(None));
    }

    #[test]
    fn boot_reference_functions_report_their_declared_scope() {
        for (source, setting) in [
            ("secret(\"logical/path\")", "HttpClient.auth_bearer"),
            ("env(\"SERVICE_URL\")", "HttpClient.url"),
        ] {
            let diagnostics = compile(source, &Signature::new())
                .expect_err("a boot reference is not an ordinary expression call");
            assert!(
                diagnostics[0].message.contains("admitted only")
                    && diagnostics[0].message.contains(setting),
                "{diagnostics:?}"
            );
            assert!(!diagnostics[0].message.contains("unknown function"));
        }
    }

    #[test]
    fn duplicate_map_keys_are_refused_statically() {
        let diagnostics = compile("{'a': 1, 'a': 2}", &Signature::new()).unwrap_err();
        assert!(diagnostics[0].message.starts_with("duplicate map key"));
    }

    #[test]
    fn timestamps_have_fixed_widths_and_never_panic() {
        // RFC 3339 widths are fixed; and no user string may panic the
        // evaluator — the extreme year is a value error, not an abort.
        for bad in [
            "9223372036854775807-01-01T00:00:00Z",
            "2026-2-3T4:5:6Z",
            "26-01-01T00:00:00Z",
            "2026-01-01T00:00:00",
        ] {
            let errors = compile(&format!("timestamp(\"{bad}\")"), &Signature::new()).unwrap_err();
            assert!(
                errors[0].message.contains("valid UTC timestamp"),
                "{bad}: {errors:?}"
            );
        }
    }

    #[test]
    fn timestamps_respect_the_calendar() {
        for bad in [
            "2026-02-31T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2025-02-29T00:00:00Z",
        ] {
            let errors = compile(&format!("timestamp(\"{bad}\")"), &Signature::new()).unwrap_err();
            assert!(
                errors[0].message.contains("valid UTC timestamp"),
                "{bad}: {errors:?}"
            );
        }
        assert_eq!(
            eval_const("timestamp(\"2024-02-29T00:00:00Z\")"),
            eval_const("timestamp(\"2024-02-28T00:00:00Z\") + duration(\"24h\")")
        );
    }

    #[test]
    fn const_eval_reduces_initializers() {
        let tree = compile_ok(
            "retries * 2",
            &Signature::new().with("retries", DataType::INT),
        );
        let mut consts = BTreeMap::new();
        consts.insert(String::from("retries"), Value::Int(3));
        assert_eq!(const_eval(&tree, &consts).unwrap(), Value::Int(6));
        assert!(const_eval(&tree, &BTreeMap::new()).is_err());
    }

    #[test]
    fn host_constructed_tagged_values_are_checked_and_evaluated() {
        let payload = StructType::new(alloc::vec![TypeField::new("code", DataType::INT)])
            .expect("a closed payload");
        let union = TaggedUnionType::new(alloc::vec![
            crate::datatype::TaggedCase::new("Exited", payload).expect("a named case"),
        ])
        .expect("a tagged union");
        let root = Expr::Tagged {
            union: Box::new(union.clone()),
            case: String::from("Exited"),
            fields: alloc::vec![(String::from("code"), Expr::Literal(Value::Int(0)))],
        };
        assert_eq!(
            check(&root, &Signature::new(), None).expect("the tree is valid"),
            DataType::TaggedUnion(union.clone())
        );
        let tree = Tree {
            root: root.clone(),
            ty: DataType::TaggedUnion(union),
        };
        assert_eq!(
            const_eval(&tree, &BTreeMap::new()).expect("the constructor is constant"),
            Value::TaggedUnion(Box::new(crate::value::TaggedUnionValue {
                case: String::from("Exited"),
                payload: alloc::vec![(String::from("code"), Value::Int(0))],
            }))
        );

        let Expr::Tagged { union, case, .. } = root else {
            unreachable!("constructed above")
        };
        let forged = Expr::Tagged {
            union,
            case,
            fields: alloc::vec![(String::from("message"), Expr::Literal(Value::Int(0)))],
        };
        assert!(check(&forged, &Signature::new(), None).is_err());
    }
}
