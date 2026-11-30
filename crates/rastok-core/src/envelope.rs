//! Data and metadata carried through the graph.
//!
//! Governing rule: [`envelope.md`] — the single source of truth for the
//! envelope's structure, identity, and `meta.sys` reserved fields. An
//! envelope is immutable: a transaction never mutates one, it emits new
//! ones.
//!
//! This module owns the envelope and its representation state. Materialized
//! logical values are owned by [`crate::value`]; [`Value`] is re-exported
//! here so the envelope API keeps one obvious entry point without defining a
//! second value domain. The full derivation recipes (`root_id`,
//! `emission_id`) belong to the journal's `ids` module.
//!
//! [`envelope.md`]: https://github.com/rastok-io/rastok/blob/main/docs/spec/envelope.md

use crate::{datatype::DataType, instance};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::OnceCell;
use core::fmt;

pub use crate::value::Value;

/// Maximum characters in the complete external content type, including parameters.
pub const CONTENT_TYPE_MAX_CHARS: u32 = 255;

/// The closed domains of the journal's identity recipes (`envelope.md` §2).
/// Explicit discriminants are the wire bytes; declaration order has no meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum IdKind {
    /// An envelope admitted from the world.
    Root = 0x01,
    /// An envelope emitted by a transaction.
    Emission = 0x02,
    /// A Loop application admitted again.
    LoopAdmission = 0x03,
    /// A Retry attempt admitted again.
    RetryAdmission = 0x04,
    /// An outgoing Call for one delivery and prepared request.
    Call = 0x05,
    /// One logical Session, independently of its physical connection.
    Session = 0x06,
    /// One write within a Session.
    SessionWrite = 0x07,
    /// A Loop run opened by an exact admission.
    LoopRun = 0x08,
    /// One command addressed to a Loop run.
    LoopCommand = 0x09,
    /// A Retry operation opened by an exact delivery.
    RetryOperation = 0x0a,
    /// One envelope delivered along one edge.
    Delivery = 0x0b,
    /// One instance generation's lifetime obligation.
    InstanceLifetime = 0x0c,
    /// One bounded phase of an instance's Closing.
    InstanceClosing = 0x0d,
    /// One explicit stop command for an exact generation.
    InstanceStop = 0x0e,
    /// The canonical name of an attested decoder (attestation is an M2 gate).
    Decoder = 0x0f,
}

impl From<IdKind> for u8 {
    fn from(kind: IdKind) -> Self {
        kind as u8
    }
}

/// A byte which does not name an allocated identity recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownIdKind(pub u8);

impl fmt::Display for UnknownIdKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown identity kind byte {:#04x}", self.0)
    }
}

impl core::error::Error for UnknownIdKind {}

impl TryFrom<u8> for IdKind {
    type Error = UnknownIdKind;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::Root),
            0x02 => Ok(Self::Emission),
            0x03 => Ok(Self::LoopAdmission),
            0x04 => Ok(Self::RetryAdmission),
            0x05 => Ok(Self::Call),
            0x06 => Ok(Self::Session),
            0x07 => Ok(Self::SessionWrite),
            0x08 => Ok(Self::LoopRun),
            0x09 => Ok(Self::LoopCommand),
            0x0a => Ok(Self::RetryOperation),
            0x0b => Ok(Self::Delivery),
            0x0c => Ok(Self::InstanceLifetime),
            0x0d => Ok(Self::InstanceClosing),
            0x0e => Ok(Self::InstanceStop),
            0x0f => Ok(Self::Decoder),
            other => Err(UnknownIdKind(other)),
        }
    }
}

/// Deterministically derived 128-bit identity (`envelope.md` §2). The
/// physical type is a fixed 128-bit value; no random bits ever enter an
/// id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id([u8; 16]);

impl Id {
    /// Derives an id from an [`IdKind`] and length-prefixed frames — the
    /// injective framing of `envelope.md` §2:
    ///
    /// ```text
    /// input    = id_kind ++ ( u32_le(len(field)) ++ bytes(field) )*
    /// id       = first 128 bits of blake3(input)
    /// ```
    ///
    /// Length-prefixing kills concatenation ambiguity; the domain byte
    /// separates derivations whose arities could otherwise realign. The
    /// recipe vocabulary (which tag, which fields, their encodings) is
    /// owned by the journal's `ids` module.
    #[must_use]
    pub fn derive(id_kind: IdKind, fields: &[&[u8]]) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&[u8::from(id_kind)]);
        for field in fields {
            let len = u32::try_from(field.len())
                .unwrap_or_else(|_| unreachable!("an identity frame never approaches 4 GiB"));
            hasher.update(&len.to_le_bytes());
            hasher.update(field);
        }
        let mut bytes = [0u8; 16];
        hasher.finalize_xof().fill(&mut bytes);
        Self(bytes)
    }

    /// Wraps raw id bytes, for journal decoding and fixtures.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// The raw 16 bytes — the `parent_id` encoding in the framing.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// Scalar leaf admitted by a metadata namespace.
///
/// Payload values use [`Value`] directly. Metadata deliberately remains a
/// smaller domain; [`MetaValue`] closes the few supported containers around
/// this scalar rather than duplicating the payload value algebra.
#[derive(Debug, Clone, PartialEq)]
pub enum Scalar {
    /// Boolean.
    Bool(bool),
    /// 64-bit signed integer.
    Int(i64),
    /// IEEE-754 double. Carries no `Eq`: `NaN != NaN` stands.
    Double(f64),
    /// UTF-8 string.
    String(String),
    /// Opaque bytes.
    Bytes(Vec<u8>),
    /// An exact decimal — `unscaled × 10^(−scale)`, at most 38
    /// significant digits (D-2026-08-10-7). Typed decimals keep
    /// their declared scale; document-origin dynamics carry the
    /// minimal scale, `decimal("…")` dynamics their DECLARED scale
    /// (D-2026-08-13-1).
    Decimal {
        /// The unscaled coefficient.
        unscaled: i128,
        /// Digits after the point (negative = trailing zeros).
        scale: i32,
    },
}

/// Per-envelope representation tag of encoded `data` bytes
/// (`envelope.md` §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// Opaque bytes; `meta.ext.content_type` names them externally.
    Raw,
    /// A logical value in the canonical CBOR profile.
    Ccbor,
    /// Arrow IPC-encoded table.
    ArrowIpc,
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Raw => "raw",
            Self::Ccbor => "ccbor",
            Self::ArrowIpc => "arrow-ipc",
        })
    }
}

/// The payload — the normative field's two states (`envelope.md` §5).
#[derive(Debug, Clone)]
pub enum Data {
    /// Original bytes preserved, with their representation tag. The
    /// materialized cache is lazy, never causal, and never serialized;
    /// equality ignores it.
    Encoded {
        /// How the bytes are represented now.
        encoding: Encoding,
        /// The original bytes, shared unchanged across journal and deliveries.
        bytes: Arc<[u8]>,
        /// Lazy materialization, filled at most once on first
        /// structural access.
        value_cache: OnceCell<Value>,
    },
    /// A value created in memory by the graph, with no original bytes.
    Materialized(Value),
}

impl Data {
    /// Wraps encoded bytes with an empty materialization cache.
    #[must_use]
    pub fn encoded(encoding: Encoding, bytes: impl Into<Vec<u8>>) -> Self {
        Self::Encoded {
            encoding,
            bytes: Arc::from(bytes.into()),
            value_cache: OnceCell::new(),
        }
    }

    /// Wraps a value created in memory.
    #[must_use]
    pub fn materialized(value: Value) -> Self {
        Self::Materialized(value)
    }

    /// The materialized view, if one exists without decoding work:
    /// the value created in memory, or an already-filled cache.
    #[must_use]
    pub fn materialized_value(&self) -> Option<&Value> {
        match self {
            Self::Materialized(value) => Some(value),
            Self::Encoded { value_cache, .. } => value_cache.get(),
        }
    }

    /// The materialized view, decoding through `decode` on first
    /// structural access — the transcode-once rule of `envelope.md`
    /// §5.1. A value created in memory never decodes; a successful decode
    /// caches at most once. A failed decode caches nothing: the typed
    /// error reaches the caller, and a later attempt may retry.
    ///
    /// # Errors
    ///
    /// Whatever `decode` reports — the decode error stays typed, never
    /// flattened or swallowed.
    pub fn materialize_with<E>(
        &self,
        decode: impl FnOnce(Encoding, &[u8]) -> Result<Value, E>,
    ) -> Result<&Value, E> {
        match self {
            Self::Materialized(value) => Ok(value),
            Self::Encoded {
                encoding,
                bytes,
                value_cache,
            } => {
                if let Some(value) = value_cache.get() {
                    return Ok(value);
                }
                let value = decode(*encoding, bytes)?;
                Ok(value_cache.get_or_init(|| value))
            }
        }
    }
}

impl PartialEq for Data {
    /// Equality is causal: raw bytes never become a logical value by guessing
    /// their content. A canonical value's encoded and materialized states are
    /// two views of the same DATA; the cache contributes nothing.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Encoded {
                    encoding, bytes, ..
                },
                Self::Encoded {
                    encoding: other_encoding,
                    bytes: other_bytes,
                    ..
                },
            ) => encoding == other_encoding && bytes == other_bytes,
            (Self::Materialized(value), Self::Materialized(other_value)) => value == other_value,
            (
                Self::Materialized(value),
                Self::Encoded {
                    encoding: Encoding::Ccbor,
                    bytes,
                    ..
                },
            )
            | (
                Self::Encoded {
                    encoding: Encoding::Ccbor,
                    bytes,
                    ..
                },
                Self::Materialized(value),
            ) => {
                crate::canonical_cbor::encode(&crate::canonical::value(value)).as_slice()
                    == bytes.as_ref()
            }
            _ => false,
        }
    }
}

/// Runtime-owned identity and lineage metadata — the four `sys` fields
/// of `envelope.md` §1.1.
///
/// Read-only by construction: built through [`MetaSys::root`] or
/// [`MetaSys::emission`], which encode the lineage invariants — a root
/// is its own origin, and an emission inherits its parent's origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaSys {
    id: Id,
    parent_id: Option<Id>,
    origin_id: Id,
    graph_version: u64,
}

impl MetaSys {
    /// Constructs the four `sys` fields of a root envelope: no parent,
    /// and the envelope is its own origin (`origin_id == id`).
    #[must_use]
    pub fn root(id: Id, graph_version: u64) -> Self {
        Self {
            id,
            parent_id: None,
            origin_id: id,
            graph_version,
        }
    }

    /// Constructs the four `sys` fields of an emitted envelope: the parent
    /// is the cause, and the origin is inherited from it unchanged.
    #[must_use]
    pub fn emission(id: Id, parent: &MetaSys, graph_version: u64) -> Self {
        Self {
            id,
            parent_id: Some(parent.id),
            origin_id: parent.origin_id,
            graph_version,
        }
    }

    /// Unique derived identity.
    #[must_use]
    pub fn id(&self) -> Id {
        self.id
    }

    /// The immediate ancestor envelope; `None` at inbound. The chain of
    /// parents is the lineage.
    #[must_use]
    pub fn parent_id(&self) -> Option<Id> {
        self.parent_id
    }

    /// The lineage root's id; equals [`Self::id`] on a root envelope.
    #[must_use]
    pub fn origin_id(&self) -> Id {
        self.origin_id
    }

    /// Sequential build number of the emitting graph; the manifest maps
    /// it to hashes and schemas.
    #[must_use]
    pub fn graph_version(&self) -> u64 {
        self.graph_version
    }

    /// Whether this envelope is a lineage root.
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.parent_id.is_none()
    }
}

/// Leaf of a writable `meta` namespace: flat by namespace, with a closed
/// value carrier (`scalar | array<scalar> | map<string,array<scalar>>`).
#[derive(Debug, Clone, PartialEq)]
pub enum MetaValue {
    /// Scalar leaf.
    Scalar(Scalar),
    /// Array-of-scalar leaf.
    Array(Vec<Scalar>),
    /// String-keyed map whose values are ordered scalar arrays.
    ///
    /// HTTP's lossless header projection is the first standard metadata
    /// field that needs this shape. Keeping the carrier closed to this one
    /// level preserves the flat namespace rule: the map is the value of one
    /// leaf, never another metadata namespace.
    Map(BTreeMap<String, Vec<Scalar>>),
}

/// One writable, flat `meta` namespace.
pub type Namespace = BTreeMap<String, MetaValue>;

/// Where an envelope-builder write lands — resolved at check, never
/// re-interpreted from strings at run time. The checker owns the
/// zone rules (three zones, no alias, `meta.sys` refused —
/// D-2026-08-10-1); the runtime only executes a verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteTarget {
    /// A payload write; the empty path replaces `data` whole.
    Data(Vec<String>),
    /// A field of the application zone — the FLAT dotted key
    /// (`"audit.origin"`); the projection nests, storage does not
    /// (D-2026-08-10-1).
    App(String),
    /// A field of the external-context zone — flat key, vocabulary
    /// owned by the connector sheets plus standard `content_type` and
    /// `session_id` (D-2026-08-10-4, D-2026-08-25-1).
    Ext(String),
}

/// Runtime and application metadata: the four reserved `sys` fields and
/// the two writable zones — `app` (application-owned) and `ext`
/// (external-boundary context). Exactly three zones, no other root
/// (D-2026-08-10-1).
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    sys: MetaSys,
    app: Namespace,
    ext: Namespace,
}

impl Meta {
    /// Starts metadata around the four runtime-assigned `sys` fields, with empty writable
    /// namespaces.
    #[must_use]
    pub fn new(sys: MetaSys) -> Self {
        Self {
            sys,
            app: Namespace::new(),
            ext: Namespace::new(),
        }
    }

    /// Replaces the `app` namespace at construction time.
    #[must_use]
    pub fn with_app(mut self, app: Namespace) -> Self {
        self.app = app;
        self
    }

    /// Sets the external-context zone at construction time.
    #[must_use]
    pub fn with_ext(mut self, ext: Namespace) -> Self {
        self.ext = ext;
        self
    }

    /// The four reserved, runtime-owned `sys` fields.
    #[must_use]
    pub fn sys(&self) -> &MetaSys {
        &self.sys
    }

    /// The application zone — flat dotted keys, read/write.
    #[must_use]
    pub fn app(&self) -> &Namespace {
        &self.app
    }

    /// The external-context zone — flat dotted keys, written by
    /// boundaries and rewritable by handlers (D-2026-08-10-1).
    #[must_use]
    pub fn ext(&self) -> &Namespace {
        &self.ext
    }
}

/// Immutable emitted message: `meta` written on the outside, `data`
/// sealed inside. There is no mutating surface — a transaction emits
/// new envelopes instead.
#[derive(Debug, Clone)]
pub struct Envelope {
    meta: Meta,
    data: Data,
    // A delivery may read a value in a different schema. Neither the
    // conversion nor its cache belongs to the identity or the journal.
    reading: Option<Box<PortReading>>,
}

#[derive(Debug, Clone)]
struct PortReading {
    conversions: Vec<(DataType, DataType)>,
    cache: OnceCell<Result<Data, crate::runtime::Fault>>,
}

impl PartialEq for Envelope {
    fn eq(&self, other: &Self) -> bool {
        self.meta == other.meta && self.data == other.data
    }
}

impl Envelope {
    /// Seals metadata and payload into an envelope.
    #[must_use]
    pub fn new(meta: Meta, data: Data) -> Self {
        Self {
            meta,
            data,
            reading: None,
        }
    }

    /// The metadata.
    #[must_use]
    pub fn meta(&self) -> &Meta {
        &self.meta
    }

    /// The sealed payload, including for a delivery read through a wider port.
    #[must_use]
    pub fn data(&self) -> &Data {
        &self.data
    }

    /// A join or temporal readmission changes metadata, not the retained
    /// payload or the type in which the Node reads that payload.
    pub(crate) fn with_meta(&self, meta: Meta) -> Self {
        Self {
            meta,
            data: self.data.clone(),
            reading: self.reading.clone(),
        }
    }

    pub(crate) fn widened_for_port(&self, from: &DataType, to: &DataType) -> Option<Box<Self>> {
        if !from.changes_carrier_to(to) || !from.is_assignable_to(to) {
            return None;
        }
        let mut conversions = self
            .reading
            .as_ref()
            .map_or_else(Vec::new, |r| r.conversions.clone());
        conversions.push((from.clone(), to.clone()));
        Some(Box::new(Self {
            meta: self.meta.clone(),
            data: self.data.clone(),
            reading: Some(Box::new(PortReading {
                conversions,
                cache: OnceCell::new(),
            })),
        }))
    }

    /// The logical payload at this port. Transport and inspection of the
    /// sealed envelope do not demand a decode or change its canonical bytes.
    ///
    /// # Errors
    /// An unreadable encoded payload or a value outside its wire schema.
    pub fn port_data(&self) -> Result<&Data, crate::runtime::Fault> {
        let Some(reading) = &self.reading else {
            return Ok(&self.data);
        };
        let Some((first, _)) = reading.conversions.first() else {
            return Ok(&self.data);
        };
        reading
            .cache
            .get_or_init(|| {
                let mut value = crate::runtime::DataSlot::typed(&self.data, first).materialize()?;
                for (from, to) in &reading.conversions {
                    value = from.convert_value(value, to).ok_or_else(|| {
                        crate::runtime::Fault::Opaque(alloc::format!(
                            "a wire value of type {from} cannot be read as {to}"
                        ))
                    })?;
                }
                Ok(Data::materialized(value))
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

/// An execution-local index into the delivery-route table. It is not a
/// journal identity or necessarily a spatial edge: temporal readmissions
/// have their own cursor paths without entering the plan's DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EdgeIndex(pub(crate) usize);

/// One delivery waiting in a mailbox. Its route supplies the arrival port
/// and canonical cursor path; neither string is copied into each delivery.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    /// The route in this execution's delivery-route table.
    pub edge: EdgeIndex,
    /// The position on that edge — the consumed cursor.
    pub seq: u64,
    /// The complete upstream instance reference that owns this cursor.
    pub source_instance: instance::Generation,
    /// The delivered envelope.
    pub envelope: Envelope,
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn identity_kinds_keep_their_explicit_bytes_and_refuse_every_other_byte() {
        let registry = [
            (0x01, IdKind::Root),
            (0x02, IdKind::Emission),
            (0x03, IdKind::LoopAdmission),
            (0x04, IdKind::RetryAdmission),
            (0x05, IdKind::Call),
            (0x06, IdKind::Session),
            (0x07, IdKind::SessionWrite),
            (0x08, IdKind::LoopRun),
            (0x09, IdKind::LoopCommand),
            (0x0a, IdKind::RetryOperation),
            (0x0b, IdKind::Delivery),
            (0x0c, IdKind::InstanceLifetime),
            (0x0d, IdKind::InstanceClosing),
            (0x0e, IdKind::InstanceStop),
            (0x0f, IdKind::Decoder),
        ];
        for byte in 0..=u8::MAX {
            match registry.iter().find(|(tag, _)| *tag == byte) {
                Some((_, kind)) => {
                    assert_eq!(IdKind::try_from(byte), Ok(*kind));
                    assert_eq!(u8::from(*kind), byte);
                    // Construct the framing independently of the enum projection.
                    let expected = blake3::hash(&[byte, 1, 0, 0, 0, b'x']);
                    assert_eq!(
                        Id::derive(*kind, &[b"x"]).as_bytes(),
                        &expected.as_bytes()[..16]
                    );
                }
                None => assert_eq!(IdKind::try_from(byte), Err(UnknownIdKind(byte))),
            }
        }
    }

    #[test]
    fn id_framing_is_injective() {
        let split_one = Id::derive(crate::envelope::IdKind::Emission, &[b"ab", b"c"]);
        let split_two = Id::derive(crate::envelope::IdKind::Emission, &[b"a", b"bc"]);
        assert_ne!(split_one, split_two);
        assert_eq!(
            split_one,
            Id::derive(crate::envelope::IdKind::Emission, &[b"ab", b"c"])
        );
    }

    #[test]
    fn id_domains_are_separated() {
        assert_ne!(
            Id::derive(crate::envelope::IdKind::Root, &[b"x"]),
            Id::derive(crate::envelope::IdKind::Emission, &[b"x"])
        );
    }

    #[test]
    fn id_derivation_is_pinned_byte_for_byte() {
        let id = Id::derive(
            crate::envelope::IdKind::Root,
            &[b"inbound", &7u64.to_le_bytes()],
        );
        assert_eq!(id.to_string(), "78cf0ba5304d78c7857726f182eb0706");
        assert_eq!(Id::from_bytes(*id.as_bytes()), id);
    }

    #[test]
    fn a_root_is_its_own_origin() {
        let id = Id::derive(
            crate::envelope::IdKind::Root,
            &[b"inbound", &0u64.to_le_bytes()],
        );
        let root = MetaSys::root(id, 42);
        assert_eq!(root.origin_id(), root.id());
        assert_eq!(root.parent_id(), None);
        assert!(root.is_root());
        assert_eq!(root.graph_version(), 42);
    }

    #[test]
    fn a_lineage_keeps_its_origin_constant() {
        let root = MetaSys::root(
            Id::derive(
                crate::envelope::IdKind::Root,
                &[b"inbound", &0u64.to_le_bytes()],
            ),
            1,
        );
        let hop_one = MetaSys::emission(
            Id::derive(crate::envelope::IdKind::Emission, &[b"a"]),
            &root,
            1,
        );
        let hop_two = MetaSys::emission(
            Id::derive(crate::envelope::IdKind::Emission, &[b"b"]),
            &hop_one,
            1,
        );
        assert_eq!(hop_one.parent_id(), Some(root.id()));
        assert_eq!(hop_two.parent_id(), Some(hop_one.id()));
        assert_eq!(hop_one.origin_id(), root.id());
        assert_eq!(hop_two.origin_id(), root.id());
        assert!(!hop_two.is_root());
    }

    /// The test decoders' error type; any typed error travels intact.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct DecodeFault(&'static str);

    #[test]
    fn cloned_payloads_share_original_bytes_without_changing_the_canonical_form() {
        let source = Data::encoded(Encoding::Raw, alloc::vec![0xa5; 4096]);
        let form = crate::canonical::data(&source);
        let copy = source.clone();
        let Data::Encoded { bytes, .. } = &source else {
            unreachable!()
        };
        let Data::Encoded { bytes: copied, .. } = &copy else {
            unreachable!()
        };
        assert_eq!(bytes.as_ptr(), copied.as_ptr());
        assert_eq!(source, copy);
        assert_eq!(crate::canonical::data(&copy), form);
        copy.materialize_with(|_, bytes| Ok::<_, DecodeFault>(Value::Bytes(bytes.to_vec())))
            .unwrap();
        assert_eq!(source, copy);
        assert_eq!(crate::canonical::data(&copy), form);
        drop(source);
        assert_eq!(crate::canonical::data(&copy), form);
    }

    #[test]
    fn data_equality_is_causal_and_ignores_the_cache() {
        let plain = Data::encoded(Encoding::Raw, *b"{\"n\":1}");
        let cached = Data::encoded(Encoding::Raw, *b"{\"n\":1}");
        cached
            .materialize_with(|_, _| Ok::<_, DecodeFault>(Value::Int(1)))
            .unwrap();
        assert_eq!(plain, cached);
        assert_ne!(plain, Data::encoded(Encoding::ArrowIpc, *b"{\"n\":1}"));
    }

    #[test]
    fn materialization_decodes_at_most_once() {
        let data = Data::encoded(Encoding::Raw, *b"7");
        assert_eq!(data.materialized_value(), None);
        let mut decode_runs = 0;
        for _ in 0..3 {
            let value = data
                .materialize_with(|encoding, bytes| {
                    decode_runs += 1;
                    assert_eq!(encoding, Encoding::Raw);
                    assert_eq!(bytes, b"7");
                    Ok::<_, DecodeFault>(Value::Int(7))
                })
                .unwrap();
            assert_eq!(value, &Value::Int(7));
        }
        assert_eq!(decode_runs, 1);
        assert_eq!(data.materialized_value(), Some(&Value::Int(7)));
    }

    #[test]
    fn a_failed_decode_stays_typed_and_caches_nothing() {
        let data = Data::encoded(Encoding::Raw, *b"not json");
        let fault = data
            .materialize_with(|_, _| Err::<Value, _>(DecodeFault("malformed document")))
            .unwrap_err();
        assert_eq!(fault, DecodeFault("malformed document"));
        // The failure poisoned nothing: no cache, and a later decode
        // may succeed.
        assert_eq!(data.materialized_value(), None);
        let value = data
            .materialize_with(|_, _| Ok::<_, DecodeFault>(Value::Int(1)))
            .unwrap();
        assert_eq!(value, &Value::Int(1));
    }

    #[test]
    fn a_born_in_memory_value_never_decodes() {
        let data = Data::materialized(Value::String(String::from("hi")));
        let value = data
            .materialize_with(|_, _| unreachable!("no bytes to decode"))
            .unwrap_or_else(|_: DecodeFault| unreachable!());
        assert_eq!(value, &Value::String(String::from("hi")));
    }

    #[test]
    fn an_envelope_exposes_meta_and_data_read_only() {
        let sys = MetaSys::root(
            Id::derive(
                crate::envelope::IdKind::Root,
                &[b"inbound", &0u64.to_le_bytes()],
            ),
            1,
        );
        let mut app = Namespace::new();
        app.insert(
            String::from("session_key"),
            MetaValue::Scalar(Scalar::String(String::from("s-1"))),
        );
        let mut ext = Namespace::new();
        ext.insert(
            String::from("content_type"),
            MetaValue::Scalar(Scalar::String(String::from("application/json"))),
        );
        let envelope = Envelope::new(
            Meta::new(sys).with_app(app).with_ext(ext),
            Data::encoded(Encoding::Raw, *b"{}"),
        );
        assert_eq!(
            envelope.meta().ext().get("content_type"),
            Some(&MetaValue::Scalar(Scalar::String(String::from(
                "application/json"
            ))))
        );
        assert_eq!(
            envelope.meta().app().get("session_key"),
            Some(&MetaValue::Scalar(Scalar::String(String::from("s-1"))))
        );
        assert_eq!(envelope.data(), &Data::encoded(Encoding::Raw, *b"{}"));
    }
}
