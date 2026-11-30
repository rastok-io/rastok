//! Static propagation and safe presentation of schema annotations.
//!
//! This module owns no logical typing rule. It consumes already resolved
//! [`DataType`]s and the sparse tables beside them, then derives the policy of
//! expression results. The plan validator runs the same functions as the
//! source compiler; execution never reconstructs policy from field names.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::datatype::DataType;
use crate::expr::{self, Expr, NarrowTarget, Signature};
use crate::schema_annotation::{
    AnnotationKind, AnnotationSet, AnnotationTable, DataAnnotation, SchemaAnnotationError,
    SchemaPath, SchemaPathSegment,
};
use crate::value::Value;

/// One resolved value visible while deriving an expression's policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    ty: DataType,
    annotations: AnnotationTable,
}

impl Binding {
    #[must_use]
    pub(crate) const fn new(ty: DataType, annotations: AnnotationTable) -> Self {
        Self { ty, annotations }
    }

    #[must_use]
    pub(crate) const fn ty(&self) -> &DataType {
        &self.ty
    }

    #[must_use]
    pub(crate) const fn annotations(&self) -> &AnnotationTable {
        &self.annotations
    }
}

/// Closed immutable environment used by policy derivation.
#[derive(Debug, Clone, Default)]
pub(crate) struct Environment {
    bindings: BTreeMap<String, Binding>,
}

impl Environment {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub(crate) fn with(
        mut self,
        name: impl Into<String>,
        ty: DataType,
        annotations: AnnotationTable,
    ) -> Self {
        self.bindings
            .insert(name.into(), Binding::new(ty, annotations));
        self
    }

    pub(crate) fn insert(
        &mut self,
        name: impl Into<String>,
        ty: DataType,
        annotations: AnnotationTable,
    ) {
        self.bindings
            .insert(name.into(), Binding::new(ty, annotations));
    }

    pub(crate) fn bindings(&self) -> impl Iterator<Item = (&String, &Binding)> {
        self.bindings.iter()
    }

    /// Restores the cell's declared shape and accumulated policy after a
    /// write; member facts from the pre-write value no longer apply.
    pub(crate) fn assign_state(&mut self, name: &str, ty: DataType, annotations: AnnotationTable) {
        self.bindings.retain(|path, _| {
            !path
                .strip_prefix(name)
                .is_some_and(|suffix| suffix.starts_with('.'))
        });
        self.insert(name, ty, annotations);
    }

    /// Keep only facts proved by the selected predicate, projecting policy
    /// through the same case/type narrowing as the expression checker.
    pub(crate) fn narrowed_by(&self, predicate: &Expr) -> Result<Self, PropagationError> {
        let mut branch = self.clone();
        match predicate {
            Expr::Is { expr, target } => {
                if let Expr::Path(path) = expr.as_ref() {
                    let source = derive(expr, self, &self.signature())?;
                    let annotations = narrow(&source, target)?;
                    let ty = match target.as_ref() {
                        NarrowTarget::Type(target) => target.ty().clone(),
                        NarrowTarget::Case { payload, .. } => (**payload).clone(),
                    };
                    branch.insert(path.join("."), ty, annotations);
                }
            }
            Expr::Binary {
                op: expr::BinaryOp::And,
                left,
                right,
                ..
            } => {
                branch = branch.narrowed_by(left)?.narrowed_by(right)?;
            }
            _ => {}
        }
        Ok(branch)
    }

    pub(crate) fn selected_cases(
        &self,
        scrutinee: &expr::Tree,
        cases: &[String],
    ) -> Result<Self, PropagationError> {
        let mut branch = self.clone();
        if matches!(&scrutinee.root, Expr::Path(path) if path == &[String::from("data")])
            && let Some(binding) = branch.bindings.get_mut("data")
            && let DataType::TaggedUnion(union) = &binding.ty
        {
            let selected = union
                .cases()
                .iter()
                .filter(|case| cases.iter().any(|name| name == case.name()))
                .cloned()
                .collect();
            binding.ty = DataType::TaggedUnion(
                crate::datatype::TaggedUnionType::new(selected)
                    .map_err(|_| PropagationError::UnresolvedExpression)?,
            );
            binding.annotations = AnnotationTable::new(
                binding
                    .annotations
                    .entries()
                    .iter()
                    .filter(|(path, _)| {
                        !matches!(path.segments().first(),
                    Some(SchemaPathSegment::TaggedUnionCase(name)) if !cases.contains(name))
                    })
                    .map(|(path, set)| (path.clone(), set.clone()))
                    .collect(),
            )
            .map_err(PropagationError::InvalidDerivedTable)?;
        }
        Ok(branch)
    }

    fn signature(&self) -> Signature {
        self.bindings
            .iter()
            .fold(Signature::new(), |signature, (name, binding)| {
                if name == "meta" || name.ends_with(".meta") {
                    signature.with_metadata(name.clone())
                } else {
                    signature.with(name.clone(), binding.ty.clone())
                }
            })
    }

    fn resolve_path(
        &self,
        path: &[String],
        result_ty: &DataType,
    ) -> Result<Binding, PropagationError> {
        let Some((prefix, name, binding)) = (1..=path.len()).rev().find_map(|length| {
            let name = path[..length].join(".");
            self.bindings
                .get(&name)
                .map(|binding| (length, name, binding))
        }) else {
            return Err(PropagationError::UnknownBinding(path.join(".")));
        };
        if name == "meta" || name.ends_with(".meta") {
            return Ok(Binding::new(result_ty.clone(), AnnotationTable::empty()));
        }
        project_members(binding, &path[prefix..])
    }
}

/// A policy claim cannot be derived from the canonical operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropagationError {
    /// An expression path has no policy/type binding.
    UnknownBinding(String),
    /// A member path cannot be projected through its resolved type.
    InvalidProjection(String),
    /// Transported expression typing could not be independently repeated.
    UnresolvedExpression,
    /// Alternative values disagree about one exact metadata/accounting meaning.
    ConflictingMeaning {
        /// Canonical result path.
        path: SchemaPath,
        /// Measure, cost or descriptive metadata.
        kind: AnnotationKind,
    },
    /// A newly derived table violated the adjacent schema contract.
    InvalidDerivedTable(SchemaAnnotationError),
}

impl fmt::Display for PropagationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBinding(name) => write!(f, "policy binding `{name}` is unavailable"),
            Self::InvalidProjection(path) => {
                write!(f, "policy projection `{path}` does not exist in its schema")
            }
            Self::UnresolvedExpression => {
                f.write_str("the expression result cannot be re-derived for policy")
            }
            Self::ConflictingMeaning { path, kind } => write!(
                f,
                "alternative values disagree about {kind:?} meaning at {path}"
            ),
            Self::InvalidDerivedTable(reason) => {
                write!(f, "the derived annotation table is invalid: {reason}")
            }
        }
    }
}

impl core::error::Error for PropagationError {}

#[derive(Debug, Clone)]
struct Derived {
    ty: DataType,
    annotations: AnnotationTable,
}

/// Derives the annotation table of one already typed expression.
///
/// Exact projections and constructors preserve their meanings. Operators and
/// registered functions are calculations: they retain only the strongest
/// security taint of anything they inspect. No calculation manufactures a
/// measure or cost identity.
pub(crate) fn expression(
    tree: &expr::Tree,
    environment: &Environment,
) -> Result<AnnotationTable, PropagationError> {
    let signature = environment.signature();
    let derived = derive(&tree.root, environment, &signature)?;
    Ok(derived.annotations)
}

fn derive(
    expression: &Expr,
    environment: &Environment,
    signature: &Signature,
) -> Result<Derived, PropagationError> {
    // The plan's ordinary expression validator remains the type authority.
    // Dynamic `variant` access may have no more precise recursive type, but
    // policy still has one safe answer: treat the access as a calculation and
    // retain only its security taint.
    let ty = expr::rederive_type(expression, signature).unwrap_or(DataType::Variant);
    let annotations = match expression {
        Expr::Literal(_) | Expr::Asset(_) => AnnotationTable::empty(),
        Expr::Path(path) => {
            let binding = environment.resolve_path(path, &ty)?;
            return Ok(Derived {
                ty: binding.ty,
                annotations: binding.annotations,
            });
        }
        Expr::Unary { expr, .. } | Expr::Is { expr, .. } => {
            calculation([derive(expr, environment, signature)?.annotations])?
        }
        Expr::Binary {
            op: expr::BinaryOp::And,
            left,
            right,
            ..
        } => {
            // The right operand exists only under the left operand's proof,
            // exactly as in expression typing. Keep both operands' taint.
            let right_environment = environment.narrowed_by(left)?;
            calculation([
                derive(left, environment, signature)?.annotations,
                derive(right, &right_environment, &right_environment.signature())?.annotations,
            ])?
        }
        Expr::Binary { left, right, .. } => calculation([
            derive(left, environment, signature)?.annotations,
            derive(right, environment, signature)?.annotations,
        ])?,
        Expr::Call {
            function: expr::Function::Member,
            args,
        } if let [base, Expr::Literal(Value::String(name))] = args.as_slice() => {
            let base = derive(base, environment, signature)?;
            project_members(
                &Binding::new(base.ty, base.annotations),
                core::slice::from_ref(name),
            )?
            .annotations
        }
        Expr::Call { args, .. } => {
            let inputs = args
                .iter()
                .map(|argument| {
                    derive(argument, environment, signature).map(|item| item.annotations)
                })
                .collect::<Result<Vec<_>, _>>()?;
            calculation(inputs)?
        }
        Expr::Ternary {
            cond,
            then,
            otherwise,
        } => {
            let condition = derive(cond, environment, signature)?;
            let branches = alternatives([
                derive(then, environment, signature)?.annotations,
                derive(otherwise, environment, signature)?.annotations,
            ])?;
            overlay(&branches, &calculation([condition.annotations])?)?
        }
        Expr::Index { base, index } => {
            let base = derive(base, environment, signature)?;
            let index = derive(index, environment, signature)?;
            let exact = match base.ty {
                DataType::Array(_) => Some(project_segment(
                    &base.annotations,
                    &SchemaPathSegment::ArrayElement,
                )?),
                DataType::Map(_) => Some(project_segment(
                    &base.annotations,
                    &SchemaPathSegment::MapValue,
                )?),
                _ => None,
            };
            match exact {
                Some(exact) => overlay(&exact, &calculation([index.annotations])?)?,
                None => calculation([base.annotations, index.annotations])?,
            }
        }
        Expr::List(items) => {
            let items = items
                .iter()
                .map(|item| derive(item, environment, signature).map(|item| item.annotations))
                .collect::<Result<Vec<_>, _>>()?;
            let element = alternatives(items)?;
            relocate(&element, &[SchemaPathSegment::ArrayElement])?
        }
        Expr::MapLit(entries) => {
            let values = entries
                .iter()
                .map(|(_, value)| {
                    derive(value, environment, signature).map(|item| item.annotations)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let value = alternatives(values)?;
            relocate(&value, &[SchemaPathSegment::MapValue])?
        }
        Expr::Struct(fields) => {
            let mut result = AnnotationTable::empty();
            for (name, value) in fields {
                let value = derive(value, environment, signature)?;
                let value = relocate(
                    &value.annotations,
                    &[SchemaPathSegment::Field(name.clone())],
                )?;
                result = overlay(&result, &value)?;
            }
            result
        }
        Expr::Tagged { case, fields, .. } => {
            let mut payload = AnnotationTable::empty();
            for (name, value) in fields {
                let value = derive(value, environment, signature)?;
                let value = relocate(
                    &value.annotations,
                    &[SchemaPathSegment::Field(name.clone())],
                )?;
                payload = overlay(&payload, &value)?;
            }
            relocate(
                &payload,
                &[SchemaPathSegment::TaggedUnionCase(case.clone())],
            )?
        }
        Expr::As { expr, target } | Expr::TryAs { expr, target } => {
            let source = derive(expr, environment, signature)?;
            narrow(&source, target)?
        }
    };
    Ok(Derived { ty, annotations })
}

fn narrow(source: &Derived, target: &NarrowTarget) -> Result<AnnotationTable, PropagationError> {
    match target {
        NarrowTarget::Case { name, .. } => project_segment(
            &source.annotations,
            &SchemaPathSegment::TaggedUnionCase(name.clone()),
        ),
        NarrowTarget::Type(target) if source.ty == *target.ty() => Ok(source.annotations.clone()),
        NarrowTarget::Type(target) => {
            let DataType::StructuralUnion(union) = &source.ty else {
                return calculation([source.annotations.clone()]);
            };
            let Some(index) = union
                .branches()
                .iter()
                .position(|branch| branch == target.ty())
                .and_then(|index| u16::try_from(index).ok())
            else {
                return calculation([source.annotations.clone()]);
            };
            project_segment(
                &source.annotations,
                &SchemaPathSegment::StructuralUnionBranch(index),
            )
        }
    }
}

fn project_members(binding: &Binding, members: &[String]) -> Result<Binding, PropagationError> {
    if members.is_empty() {
        return Ok(binding.clone());
    }
    let mut ty = &binding.ty;
    let mut prefix = Vec::with_capacity(members.len());
    for member in members {
        match ty {
            DataType::Struct(structure) => {
                let Some(field) = structure
                    .fields()
                    .iter()
                    .find(|field| field.name() == member)
                else {
                    return Err(PropagationError::InvalidProjection(members.join(".")));
                };
                prefix.push(SchemaPathSegment::Field(member.clone()));
                ty = field.ty();
            }
            DataType::Map(map) if map.key() == &DataType::String => {
                prefix.push(SchemaPathSegment::MapValue);
                ty = map.value();
            }
            _ => return Err(PropagationError::InvalidProjection(members.join("."))),
        }
    }
    Ok(Binding::new(
        ty.clone(),
        project_prefix(&binding.annotations, &prefix)?,
    ))
}

fn project_segment(
    table: &AnnotationTable,
    segment: &SchemaPathSegment,
) -> Result<AnnotationTable, PropagationError> {
    project_prefix(table, core::slice::from_ref(segment))
}

fn project_prefix(
    table: &AnnotationTable,
    prefix: &[SchemaPathSegment],
) -> Result<AnnotationTable, PropagationError> {
    if table.is_empty() {
        return Ok(AnnotationTable::empty());
    }
    let mut rows = BTreeMap::<SchemaPath, Vec<DataAnnotation>>::new();
    for (path, set) in table.entries() {
        let segments = path.segments();
        if segments.starts_with(prefix) {
            push_annotations(
                &mut rows,
                SchemaPath::new(segments[prefix.len()..].to_vec()),
                set.annotations().iter().cloned(),
            )?;
        } else if prefix.starts_with(segments) {
            push_annotations(
                &mut rows,
                SchemaPath::root(),
                set.annotations()
                    .iter()
                    .filter_map(derived_security_annotation),
            )?;
        }
    }
    table_from_rows(rows)
}

pub(crate) fn relocate(
    table: &AnnotationTable,
    prefix: &[SchemaPathSegment],
) -> Result<AnnotationTable, PropagationError> {
    if table.is_empty() {
        return Ok(AnnotationTable::empty());
    }
    let entries = table
        .entries()
        .iter()
        .map(|(path, set)| {
            let mut segments = prefix.to_vec();
            segments.extend_from_slice(path.segments());
            (SchemaPath::new(segments), set.clone())
        })
        .collect();
    AnnotationTable::new(entries).map_err(PropagationError::InvalidDerivedTable)
}

/// Replaces one exact structural subtree in an inherited table. Ancestor
/// classifications remain in force; annotations at or below the written path
/// are replaced by the value being written.
pub(crate) fn replace_data_path(
    inherited: &AnnotationTable,
    output_type: &DataType,
    members: &[String],
    replacement: &AnnotationTable,
) -> Result<AnnotationTable, PropagationError> {
    if members.is_empty() {
        return Ok(replacement.clone());
    }
    let prefix = member_segments(output_type, members)?;
    let retained = inherited
        .entries()
        .iter()
        .filter(|(path, _)| !path.segments().starts_with(&prefix))
        .map(|(path, set)| (path.clone(), set.clone()))
        .collect();
    let retained = AnnotationTable::new(retained).map_err(PropagationError::InvalidDerivedTable)?;
    let replacement = relocate(replacement, &prefix)?;
    overlay(&retained, &replacement)
}

/// Nests a table below a generated structural position, such as Loop's
/// `LoopExpired.last_state` carrier.
pub(crate) fn nest(
    table: &AnnotationTable,
    prefix: &[SchemaPathSegment],
) -> Result<AnnotationTable, PropagationError> {
    relocate(table, prefix)
}

fn member_segments(
    root: &DataType,
    members: &[String],
) -> Result<Vec<SchemaPathSegment>, PropagationError> {
    let mut ty = root;
    let mut segments = Vec::with_capacity(members.len());
    for member in members {
        match ty {
            DataType::Struct(structure) => {
                let Some(field) = structure
                    .fields()
                    .iter()
                    .find(|field| field.name() == member)
                else {
                    return Err(PropagationError::InvalidProjection(members.join(".")));
                };
                segments.push(SchemaPathSegment::Field(member.clone()));
                ty = field.ty();
            }
            DataType::Map(map) if map.key() == &DataType::String => {
                segments.push(SchemaPathSegment::MapValue);
                ty = map.value();
            }
            _ => return Err(PropagationError::InvalidProjection(members.join("."))),
        }
    }
    Ok(segments)
}

/// Combines independent derived fragments or overlays an explicit
/// destination classification. Missing semantic annotations are not a
/// conflict here; an explicit result declaration is an auditable assertion.
pub(crate) fn overlay(
    left: &AnnotationTable,
    right: &AnnotationTable,
) -> Result<AnnotationTable, PropagationError> {
    let mut rows = table_rows(left);
    for (path, set) in right.entries() {
        for annotation in set.annotations() {
            insert_annotation(&mut rows, path.clone(), annotation.clone())?;
        }
    }
    table_from_rows(rows)
}

/// Merges values that may arrive at the same logical position. Security is a
/// conservative maximum. Measure, cost and descriptive metadata must be identical on every
/// alternative; otherwise the destination would sometimes mean something
/// its schema cannot state.
pub(crate) fn alternatives(
    tables: impl IntoIterator<Item = AnnotationTable>,
) -> Result<AnnotationTable, PropagationError> {
    let tables: Vec<_> = tables.into_iter().collect();
    let Some(first) = tables.first() else {
        return Ok(AnnotationTable::empty());
    };
    let first_semantics = semantic_rows(first);
    if tables
        .iter()
        .skip(1)
        .any(|table| semantic_rows(table) != first_semantics)
    {
        let mut candidate_paths = alloc::collections::BTreeSet::new();
        for table in &tables {
            candidate_paths.extend(table.entries().keys().cloned());
        }
        for path in candidate_paths {
            for kind in [AnnotationKind::Measure, AnnotationKind::Metadata] {
                let values: Vec<_> = tables
                    .iter()
                    .map(|table| annotations_at(table, &path, kind).collect::<Vec<_>>())
                    .collect();
                if values.windows(2).any(|pair| pair[0] != pair[1]) {
                    return Err(PropagationError::ConflictingMeaning { path, kind });
                }
            }
        }
    }
    let mut rows = BTreeMap::new();
    for table in &tables {
        for (path, set) in table.entries() {
            for annotation in set.annotations().iter().filter(|annotation| {
                matches!(
                    annotation,
                    DataAnnotation::Sensitive(_) | DataAnnotation::Secret
                )
            }) {
                insert_annotation(&mut rows, path.clone(), annotation.clone())?;
            }
        }
    }
    let mut personal_paths = alloc::collections::BTreeSet::new();
    for table in &tables {
        for (path, set) in table.entries() {
            if set
                .annotations()
                .iter()
                .any(|annotation| matches!(annotation, DataAnnotation::Personal(_)))
            {
                personal_paths.insert(path.clone());
            }
        }
    }
    for path in personal_paths {
        let mut combined: Option<crate::schema_annotation::PersonalDataClass> = None;
        let mut every_alternative_is_identifier = true;
        for table in &tables {
            let class = annotations_at(table, &path, AnnotationKind::Personal)
                .next()
                .and_then(|annotation| match annotation {
                    DataAnnotation::Personal(class) => Some(*class),
                    _ => None,
                });
            every_alternative_is_identifier &= class.is_some_and(|class| class.is_identifier());
            if let Some(class) = class {
                combined = Some(match combined {
                    None => class,
                    Some(current) => current.combine(class),
                });
            }
        }
        if let Some(class) = combined {
            let class = crate::schema_annotation::PersonalDataClass::new(
                class.is_special_category(),
                class.is_criminal_offence(),
                every_alternative_is_identifier,
            );
            insert_annotation(&mut rows, path, DataAnnotation::Personal(class))?;
        }
    }
    for (path, annotations) in first_semantics {
        for annotation in annotations {
            insert_annotation(&mut rows, path.clone(), annotation)?;
        }
    }
    table_from_rows(rows)
}

fn calculation(
    tables: impl IntoIterator<Item = AnnotationTable>,
) -> Result<AnnotationTable, PropagationError> {
    let mut rows = BTreeMap::new();
    for table in tables {
        for set in table.entries().values() {
            for annotation in set
                .annotations()
                .iter()
                .filter_map(derived_security_annotation)
            {
                insert_annotation(&mut rows, SchemaPath::root(), annotation)?;
            }
        }
    }
    table_from_rows(rows)
}

/// Collapses every security classification visible in the inputs onto the
/// result root and deliberately discards accounting meaning.
pub(crate) fn security_taint(
    tables: impl IntoIterator<Item = AnnotationTable>,
) -> Result<AnnotationTable, PropagationError> {
    calculation(tables)
}

fn table_rows(table: &AnnotationTable) -> BTreeMap<SchemaPath, Vec<DataAnnotation>> {
    let mut rows = BTreeMap::new();
    for (path, set) in table.entries() {
        rows.insert(path.clone(), set.annotations().to_vec());
    }
    rows
}

fn semantic_rows(table: &AnnotationTable) -> BTreeMap<SchemaPath, Vec<DataAnnotation>> {
    let mut rows = BTreeMap::new();
    for (path, set) in table.entries() {
        let annotations: Vec<_> = set
            .annotations()
            .iter()
            .filter(|annotation| matches!(annotation, DataAnnotation::Declared(_)))
            .cloned()
            .collect();
        if !annotations.is_empty() {
            rows.insert(path.clone(), annotations);
        }
    }
    rows
}

fn annotations_at<'a>(
    table: &'a AnnotationTable,
    path: &SchemaPath,
    kind: AnnotationKind,
) -> impl Iterator<Item = &'a DataAnnotation> {
    table
        .entries()
        .get(path)
        .into_iter()
        .flat_map(|set| set.annotations())
        .filter(move |annotation| annotation.kind() == kind)
}

fn push_annotations(
    rows: &mut BTreeMap<SchemaPath, Vec<DataAnnotation>>,
    path: SchemaPath,
    annotations: impl IntoIterator<Item = DataAnnotation>,
) -> Result<(), PropagationError> {
    for annotation in annotations {
        insert_annotation(rows, path.clone(), annotation)?;
    }
    Ok(())
}

fn insert_annotation(
    rows: &mut BTreeMap<SchemaPath, Vec<DataAnnotation>>,
    path: SchemaPath,
    annotation: DataAnnotation,
) -> Result<(), PropagationError> {
    let row = rows.entry(path.clone()).or_default();
    let Some(index) = row
        .iter()
        .position(|existing| existing.identity() == annotation.identity())
    else {
        row.push(annotation);
        return Ok(());
    };
    let existing = &row[index];
    match (existing, &annotation) {
        (DataAnnotation::Sensitive(left), DataAnnotation::Sensitive(right)) => {
            row[index] = DataAnnotation::Sensitive((*left).max(*right));
            Ok(())
        }
        (DataAnnotation::Secret, DataAnnotation::Secret) => Ok(()),
        (DataAnnotation::Personal(left), DataAnnotation::Personal(right)) => {
            row[index] = DataAnnotation::Personal(left.combine(*right));
            Ok(())
        }
        _ if existing == &annotation => Ok(()),
        _ => Err(PropagationError::ConflictingMeaning {
            path,
            kind: annotation.kind(),
        }),
    }
}

fn table_from_rows(
    rows: BTreeMap<SchemaPath, Vec<DataAnnotation>>,
) -> Result<AnnotationTable, PropagationError> {
    let entries = rows
        .into_iter()
        .filter_map(|(path, annotations)| {
            (!annotations.is_empty()).then(|| {
                AnnotationSet::new(annotations)
                    .map(|set| (path, set))
                    .map_err(PropagationError::InvalidDerivedTable)
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    AnnotationTable::new(entries).map_err(PropagationError::InvalidDerivedTable)
}

/// Whether one table contains secret-classified data anywhere.
#[must_use]
pub fn contains_secret(table: &AnnotationTable) -> bool {
    table.entries().values().any(|set| {
        set.annotations()
            .iter()
            .any(|annotation| annotation == &DataAnnotation::Secret)
    })
}

/// Whether one table contains GDPR personal-data classification anywhere.
#[must_use]
pub fn contains_personal(table: &AnnotationTable) -> bool {
    table.entries().values().any(|set| {
        set.annotations()
            .iter()
            .any(|annotation| matches!(annotation, DataAnnotation::Personal(_)))
    })
}

/// Whether formatting this schema requires consulting the redactor.
#[must_use]
pub fn requires_redaction(table: &AnnotationTable) -> bool {
    table.entries().values().any(|set| {
        set.annotations().iter().any(|annotation| {
            matches!(
                annotation,
                DataAnnotation::Sensitive(_) | DataAnnotation::Secret | DataAnnotation::Personal(_)
            )
        })
    })
}

/// A presentation wrapper that consults policy before formatting any value.
///
/// Root-classified values become one marker. Composite values retain their
/// shape while classified descendants become markers. It is intentionally a
/// formatter rather than a replacement [`Value`]: a redaction marker is not a
/// value of the original logical type and must never re-enter execution.
pub struct RedactedValue<'a> {
    value: &'a Value,
    annotations: &'a AnnotationTable,
}

impl<'a> RedactedValue<'a> {
    /// Creates a safe presentation view. Constructing the view performs no
    /// schema walk; the formatter checks each path before it visits its value.
    #[must_use]
    pub const fn new(value: &'a Value, annotations: &'a AnnotationTable) -> Self {
        Self { value, annotations }
    }
}

impl fmt::Display for RedactedValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_value(f, self.value, self.annotations, &SchemaPath::root())
    }
}

// Debugging the presentation view must not reveal the underlying value either.
impl fmt::Debug for RedactedValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&RedactedValue::new(self, &AnnotationTable::empty()), f)
    }
}

/// Whether presentation policy hides this exact path or one of its ancestors.
///
/// Hosted renderers use this before constructing their output value. It does
/// not reveal or transform data and performs no work when the table is empty.
#[must_use]
pub fn is_redacted_path(table: &AnnotationTable, path: &SchemaPath) -> bool {
    table.entries().iter().any(|(classified, set)| {
        path.segments().starts_with(classified.segments())
            && set.annotations().iter().any(|annotation| {
                matches!(
                    annotation,
                    DataAnnotation::Sensitive(_)
                        | DataAnnotation::Secret
                        | DataAnnotation::Personal(_)
                )
            })
    })
}

fn derived_security_annotation(annotation: &DataAnnotation) -> Option<DataAnnotation> {
    match annotation {
        DataAnnotation::Sensitive(_) | DataAnnotation::Secret => Some(annotation.clone()),
        DataAnnotation::Personal(class) => Some(DataAnnotation::Personal(class.derived())),
        DataAnnotation::Declared(_) => None,
    }
}

/// Formats opaque bytes using the DSL's padded base64 frontend.
pub fn source_bytes(bytes: &[u8]) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        f.write_str("base64! { ")?;
        for chunk in bytes.chunks(3) {
            let [a, b, c] = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let digit = |n: u8| char::from(DIGITS[usize::from(n)]);
            write!(
                f,
                "{}{}{}{}",
                digit(a >> 2),
                digit((a & 3) << 4 | b >> 4),
                if chunk.len() > 1 {
                    digit((b & 15) << 2 | c >> 6)
                } else {
                    '='
                },
                if chunk.len() > 2 { digit(c & 63) } else { '=' }
            )?;
        }
        f.write_str(" }")
    })
}

fn format_value(
    f: &mut fmt::Formatter<'_>,
    value: &Value,
    table: &AnnotationTable,
    path: &SchemaPath,
) -> fmt::Result {
    if is_redacted_path(table, path) {
        return f.write_str("[REDACTED]");
    }
    match value {
        Value::Array(items) => {
            f.write_str("[")?;
            let child = path.child(SchemaPathSegment::ArrayElement);
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    f.write_str(", ")?;
                }
                format_value(f, item, table, &child)?;
            }
            f.write_str("]")
        }
        Value::Map(entries) if entries.is_empty() => f.write_str("{:}"),
        Value::Map(entries) => {
            f.write_str("{")?;
            let key_path = path.child(SchemaPathSegment::MapKey);
            let value_path = path.child(SchemaPathSegment::MapValue);
            for (index, (name, item)) in entries.iter().enumerate() {
                if index != 0 {
                    f.write_str(", ")?;
                }
                if is_redacted_path(table, &key_path) {
                    f.write_str("[REDACTED]")?;
                } else {
                    write!(f, "{}", crate::value::quoted_string(name))?;
                }
                f.write_str(": ")?;
                format_value(f, item, table, &value_path)?;
            }
            f.write_str("}")
        }
        Value::KeyedMap(entries) if entries.is_empty() => f.write_str("{:}"),
        Value::KeyedMap(entries) => {
            f.write_str("{")?;
            let key_path = path.child(SchemaPathSegment::MapKey);
            let value_path = path.child(SchemaPathSegment::MapValue);
            for (index, (key, item)) in entries.iter().enumerate() {
                if index != 0 {
                    f.write_str(", ")?;
                }
                format_value(f, key, table, &key_path)?;
                f.write_str(": ")?;
                format_value(f, item, table, &value_path)?;
            }
            f.write_str("}")
        }
        Value::Struct(fields) => {
            f.write_str("{")?;
            for (index, (name, item)) in fields.iter().enumerate() {
                if index != 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{name} = ")?;
                format_value(
                    f,
                    item,
                    table,
                    &path.child(SchemaPathSegment::Field(name.clone())),
                )?;
            }
            f.write_str("}")
        }
        Value::StructuralUnion { branch, value } => format_value(
            f,
            value,
            table,
            &path.child(SchemaPathSegment::StructuralUnionBranch(*branch)),
        ),
        Value::TaggedUnion(tagged) => {
            let case_path = path.child(SchemaPathSegment::TaggedUnionCase(tagged.case.clone()));
            if is_redacted_path(table, &case_path) {
                return f.write_str("[REDACTED]");
            }
            write!(f, "{} {{", tagged.case)?;
            for (index, (name, item)) in tagged.payload.iter().enumerate() {
                if index != 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{name} = ")?;
                format_value(
                    f,
                    item,
                    table,
                    &case_path.child(SchemaPathSegment::Field(name.clone())),
                )?;
            }
            f.write_str("}")
        }
        Value::Null => f.write_str("null"),
        Value::Bool(v) => write!(f, "{v}"),
        Value::Int(v) => write!(f, "{v}"),
        Value::Uint(v) => write!(f, "{v}u"),
        Value::Double(v) => {
            let digits =
                crate::datatype::numeric::display_float(*v, crate::datatype::FloatType::Binary64);
            f.write_str(&digits)?;
            if v.is_finite() && !digits.contains(['.', 'e', 'E']) {
                f.write_str(".0")?;
            }
            Ok(())
        }
        Value::String(s) => {
            // The string reader has no Unicode-escape notation. Use the JSON
            // frontend if a control character needs more than its named escapes.
            if s.chars()
                .any(|c| c < ' ' && !matches!(c, '\n' | '\r' | '\t'))
            {
                f.write_str("json! ")?;
            }
            write!(f, "{}", crate::value::quoted_string(s))
        }
        Value::Enum(symbol) => f.write_str(symbol),
        Value::Duration(ns) => write!(
            f,
            "duration(\"{}\")",
            crate::time::Duration::from_nanoseconds(*ns)
        ),
        Value::Timestamp(t) => write!(f, "{t}"),
        Value::Decimal { unscaled, scale } if *scale < 0 => {
            write!(f, "decimal(\"{unscaled}e{}\")", scale.unsigned_abs())
        }
        Value::Decimal { unscaled, scale } => {
            let mut digits = String::new();
            if crate::json::write_decimal(*unscaled, *scale, &mut digits).is_err() {
                return write!(
                    f,
                    "<invalid decimal: coefficient {unscaled}, scale {scale}>"
                );
            }
            write!(f, "decimal(\"{digits}\")")
        }
        Value::Bytes(bytes) => write!(f, "{}", source_bytes(bytes)),
        // These logical carriers have no standalone value constructor in the DSL.
        Value::Date(days) => write!(f, "<date: {days} days since 1970-01-01>"),
        Value::Time(ns) => write!(f, "<time: {ns} ns since midnight>"),
        Value::TimestampNtz(t) => write!(
            f,
            "<timestamp_ntz: {} seconds, {} ns since 1970-01-01>",
            t.seconds(),
            t.nanoseconds()
        ),
        Value::Interval {
            months,
            days,
            nanoseconds,
        } => write!(
            f,
            "<interval: {months} months, {days} days, {nanoseconds} ns>"
        ),
        Value::Uuid(bytes) => {
            f.write_str("<uuid: ")?;
            for (index, byte) in bytes.iter().enumerate() {
                if matches!(index, 4 | 6 | 8 | 10) {
                    f.write_str("-")?;
                }
                write!(f, "{byte:02x}")?;
            }
            f.write_str(">")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datatype::{StructType, TypeField};
    use crate::schema_annotation::{PersonalDataClass, SensitivityLevel};
    use alloc::boxed::Box;
    use alloc::format;
    use alloc::vec;

    fn set(annotation: DataAnnotation) -> AnnotationSet {
        AnnotationSet::new(vec![annotation])
            .unwrap_or_else(|error| panic!("one annotation is valid: {error}"))
    }

    fn table(path: SchemaPath, annotation: DataAnnotation) -> AnnotationTable {
        AnnotationTable::new(vec![(path, set(annotation))])
            .unwrap_or_else(|error| panic!("one row is valid: {error}"))
    }

    fn record_type() -> DataType {
        DataType::Struct(
            StructType::new(vec![
                TypeField::new("prompt", DataType::String),
                TypeField::new("tokens", DataType::INT),
            ])
            .unwrap_or_else(|error| panic!("record type: {error}")),
        )
    }

    #[test]
    fn exact_projection_preserves_meaning_and_calculation_keeps_only_taint() {
        let prompt = SchemaPath::root().child(SchemaPathSegment::Field("prompt".into()));
        let tokens = SchemaPath::root().child(SchemaPathSegment::Field("tokens".into()));
        let source = overlay(
            &table(
                prompt,
                DataAnnotation::Sensitive(SensitivityLevel::Confidential),
            ),
            &table(
                tokens,
                crate::schema_annotation::tests::measure("tokens", "token"),
            ),
        )
        .unwrap_or_else(|error| panic!("disjoint rows: {error}"));
        let environment = Environment::new().with("data", record_type(), source);

        let projected = expression(
            &expr::Tree {
                root: Expr::Path(vec!["data".into(), "tokens".into()]),
                ty: DataType::INT,
            },
            &environment,
        )
        .unwrap_or_else(|error| panic!("projection: {error}"));
        assert!(matches!(
            projected
                .entries()
                .get(&SchemaPath::root())
                .map(AnnotationSet::annotations),
            Some([DataAnnotation::Declared(application)])
                if application.binding() == crate::schema_annotation::AnnotationBinding::Measure
        ));

        let calculated = expression(
            &expr::Tree {
                root: Expr::Binary {
                    op: expr::BinaryOp::Add,
                    number_types: None,
                    left: Box::new(Expr::Path(vec!["data".into(), "tokens".into()])),
                    right: Box::new(Expr::Literal(Value::Int(1))),
                },
                ty: DataType::INT,
            },
            &environment,
        )
        .unwrap_or_else(|error| panic!("calculation: {error}"));
        assert!(
            calculated.is_empty(),
            "a calculation cannot invent measure meaning"
        );
    }

    #[test]
    fn optional_reads_and_their_defaults_keep_security_classifications() {
        let root = SchemaPath::root();
        let env = Environment::new()
            .with(
                "xs",
                DataType::array(DataType::String),
                table(
                    root.child(SchemaPathSegment::ArrayElement),
                    DataAnnotation::Secret,
                ),
            )
            .with(
                "fallback",
                DataType::String,
                table(
                    SchemaPath::root(),
                    DataAnnotation::Sensitive(SensitivityLevel::Confidential),
                ),
            );
        let tree = expr::compile("xs[?0].orValue(fallback)", &env.signature()).unwrap();
        let derived = expression(&tree, &env).unwrap();
        let annotations = derived.entries()[&SchemaPath::root()].annotations();
        assert!(annotations.contains(&DataAnnotation::Secret));
        assert!(annotations.contains(&DataAnnotation::Sensitive(SensitivityLevel::Confidential)));
    }

    #[test]
    fn derivation_takes_the_maximum_security_class() {
        let source = overlay(
            &table(
                SchemaPath::root().child(SchemaPathSegment::Field("prompt".into())),
                DataAnnotation::Sensitive(SensitivityLevel::Internal),
            ),
            &table(
                SchemaPath::root().child(SchemaPathSegment::Field("tokens".into())),
                DataAnnotation::Secret,
            ),
        )
        .unwrap_or_else(|error| panic!("source table: {error}"));
        let environment = Environment::new().with("data", record_type(), source);
        let result = expression(
            &expr::Tree {
                root: Expr::Binary {
                    op: expr::BinaryOp::Eq,
                    number_types: None,
                    left: Box::new(Expr::Path(vec!["data".into(), "prompt".into()])),
                    right: Box::new(Expr::Path(vec!["data".into(), "tokens".into()])),
                },
                ty: DataType::Bool,
            },
            &environment,
        )
        .unwrap_or_else(|error| panic!("derived comparison: {error}"));
        let annotations = result
            .entries()
            .get(&SchemaPath::root())
            .map(AnnotationSet::annotations)
            .unwrap_or(&[]);
        assert_eq!(
            annotations,
            [
                DataAnnotation::Sensitive(SensitivityLevel::Internal),
                DataAnnotation::Secret,
            ]
        );
    }

    #[test]
    fn short_circuit_and_projects_policy_through_the_proven_case() {
        let ty = crate::connector::stdlib::http_client_exit_type()
            .unwrap_or_else(|error| panic!("HTTP terminal type: {error}"));
        let status = SchemaPath::root()
            .child(SchemaPathSegment::TaggedUnionCase("Completed".into()))
            .child(SchemaPathSegment::Field("status".into()));
        for annotations in [
            AnnotationTable::empty(),
            table(
                status,
                DataAnnotation::Sensitive(SensitivityLevel::Confidential),
            ),
        ] {
            for root in ["data", "reply.data"] {
                let environment = Environment::new().with(root, ty.clone(), annotations.clone());
                let predicate = expr::compile(
                    &format!("{root} is Completed && {root}.status >= 200 && {root}.status < 300"),
                    &environment.signature(),
                )
                .unwrap_or_else(|error| panic!("the guard is well typed: {error:?}"));
                let policy = expression(&predicate, &environment)
                    .unwrap_or_else(|error| panic!("a proven projection must derive: {error}"));
                assert_eq!(
                    policy,
                    security_taint([annotations.clone()])
                        .unwrap_or_else(|error| panic!("valid control taint: {error}"))
                );
                assert!(
                    expr::compile(
                        &format!("{root} is Completed || {root}.status >= 200"),
                        &environment.signature(),
                    )
                    .is_err(),
                    "OR does not prove the right-hand case"
                );
            }
        }
    }

    #[test]
    fn personal_data_propagates_but_calculation_drops_subject_identifier_meaning() {
        let prompt = SchemaPath::root().child(SchemaPathSegment::Field("prompt".into()));
        let source = table(
            prompt,
            DataAnnotation::Personal(PersonalDataClass::new(true, false, true)),
        );
        let environment = Environment::new().with("data", record_type(), source);

        let projected = expression(
            &expr::Tree {
                root: Expr::Path(vec!["data".into(), "prompt".into()]),
                ty: DataType::String,
            },
            &environment,
        )
        .unwrap_or_else(|error| panic!("personal projection: {error}"));
        assert!(matches!(
            annotations_at(&projected, &SchemaPath::root(), AnnotationKind::Personal).next(),
            Some(DataAnnotation::Personal(class))
                if class.is_special_category() && class.is_identifier()
        ));

        let derived = expression(
            &expr::Tree {
                root: Expr::Binary {
                    op: expr::BinaryOp::Eq,
                    number_types: None,
                    left: Box::new(Expr::Path(vec!["data".into(), "prompt".into()])),
                    right: Box::new(Expr::Literal(Value::String("probe".into()))),
                },
                ty: DataType::Bool,
            },
            &environment,
        )
        .unwrap_or_else(|error| panic!("personal calculation: {error}"));
        assert!(matches!(
            annotations_at(&derived, &SchemaPath::root(), AnnotationKind::Personal).next(),
            Some(DataAnnotation::Personal(class))
                if class.is_special_category() && !class.is_identifier()
        ));
    }

    #[test]
    fn personal_alternatives_keep_identifier_meaning_only_when_every_branch_has_it() {
        let path = SchemaPath::root();
        let identifier = table(
            path.clone(),
            DataAnnotation::Personal(PersonalDataClass::new(false, false, true)),
        );
        let special_non_identifier = table(
            path,
            DataAnnotation::Personal(PersonalDataClass::new(true, false, false)),
        );
        let merged = alternatives([identifier, special_non_identifier])
            .unwrap_or_else(|error| panic!("personal alternatives: {error}"));
        assert!(matches!(
            annotations_at(&merged, &SchemaPath::root(), AnnotationKind::Personal).next(),
            Some(DataAnnotation::Personal(class))
                if class.is_special_category() && !class.is_identifier()
        ));
    }

    #[test]
    fn alternative_accounting_meanings_refuse_instead_of_becoming_a_lie() {
        let cost = table(
            SchemaPath::root(),
            crate::schema_annotation::tests::measure("amount", "EUR"),
        );
        assert!(matches!(
            alternatives([cost, AnnotationTable::empty()]),
            Err(PropagationError::ConflictingMeaning {
                kind: AnnotationKind::Measure,
                ..
            })
        ));
    }

    #[test]
    fn source_values_keep_literal_delimiters_and_do_not_export_rust_wrappers() {
        let value = Value::Struct(vec![
            ("empty".into(), Value::Map(BTreeMap::new())),
            (
                "rows".into(),
                Value::Array(vec![
                    Value::String("a\"b\n".into()),
                    Value::Uint(7),
                    Value::Null,
                    Value::Double(2.0),
                    Value::Enum("Ready".into()),
                ]),
            ),
            (
                "price".into(),
                Value::Decimal {
                    unscaled: 1990,
                    scale: 2,
                },
            ),
            ("elapsed".into(), Value::Duration(1_000_000_000)),
        ]);
        assert_eq!(
            format!("{value}"),
            r#"{empty = {:}, rows = ["a\"b\n", 7u, null, 2.0, Ready], price = decimal("19.90"), elapsed = duration("1s")}"#
        );
        for (bytes, literal) in [
            (&b""[..], "base64! {  }"),
            (b"a", "base64! { YQ== }"),
            (b"ab", "base64! { YWI= }"),
            (b"abc", "base64! { YWJj }"),
        ] {
            assert_eq!(format!("{}", Value::Bytes(bytes.to_vec())), literal);
        }
    }

    #[test]
    fn redaction_happens_before_a_classified_leaf_is_formatted() {
        let annotations = table(
            SchemaPath::root().child(SchemaPathSegment::Field("prompt".into())),
            DataAnnotation::Sensitive(SensitivityLevel::Restricted),
        );
        let value = Value::Struct(vec![
            ("prompt".into(), Value::String("do not print".into())),
            ("tokens".into(), Value::Int(7)),
        ]);
        let rendered = format!("{:?}", RedactedValue::new(&value, &annotations));
        assert_eq!(rendered, "{prompt = [REDACTED], tokens = 7}");
        assert!(!rendered.contains("do not print"));
    }

    #[test]
    fn personal_data_is_redacted_without_becoming_a_sensitivity_level() {
        let annotations = table(
            SchemaPath::root(),
            DataAnnotation::Personal(PersonalDataClass::new(false, false, true)),
        );
        assert!(requires_redaction(&annotations));
        assert!(contains_personal(&annotations));
        assert!(!contains_secret(&annotations));
        let rendered = format!(
            "{:?}",
            RedactedValue::new(&Value::String("alice@example.test".into()), &annotations)
        );
        assert_eq!(rendered, "[REDACTED]");
        assert!(!rendered.contains("alice"));
    }

    #[test]
    fn redaction_covers_map_keys_and_tagged_discriminants() {
        let key_annotations = table(
            SchemaPath::root().child(SchemaPathSegment::MapKey),
            DataAnnotation::Sensitive(SensitivityLevel::Restricted),
        );
        let map = Value::Map(BTreeMap::from([(
            String::from("classified-key"),
            Value::Int(1),
        )]));
        let rendered = format!("{:?}", RedactedValue::new(&map, &key_annotations));
        assert_eq!(rendered, "{[REDACTED]: 1}");
        assert!(!rendered.contains("classified-key"));

        let case_annotations = table(
            SchemaPath::root().child(SchemaPathSegment::TaggedUnionCase(String::from(
                "ClassifiedCase",
            ))),
            DataAnnotation::Sensitive(SensitivityLevel::Confidential),
        );
        let tagged = Value::TaggedUnion(Box::new(crate::value::TaggedUnionValue {
            case: String::from("ClassifiedCase"),
            payload: vec![(String::from("value"), Value::Int(1))],
        }));
        let rendered = format!("{:?}", RedactedValue::new(&tagged, &case_annotations));
        assert_eq!(rendered, "[REDACTED]");
        assert!(!rendered.contains("ClassifiedCase"));
    }
}
