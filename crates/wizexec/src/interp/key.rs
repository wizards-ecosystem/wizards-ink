use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use wizir::numeric::FixedInt;

use super::value::{
    BLOCK_ENUM, BLOCK_STRUCT, BLOCK_TUPLE, Block, Heap, Scalar, Value, WzBytes, WzList, WzMap,
    WzSet, WzString,
};
use crate::execution::MemoryCharge;

#[derive(Debug)]
enum KeyNode {
    Int(i64),
    Fixed(FixedInt),
    Str(WzString),
    Bytes(WzBytes),
    Bool(bool),
    Tuple(Vec<usize>),
    List(Vec<usize>),
    Deque(Vec<usize>),
    Struct(u32, Vec<usize>),
    Enum(u32, u32, Vec<usize>),
    Map {
        sorted: Vec<(usize, usize)>,
        inserted: Vec<(usize, usize)>,
    },
    Set {
        sorted: Vec<usize>,
        inserted: Vec<usize>,
    },
}

#[derive(Debug)]
struct KeyArena {
    _storage: Option<MemoryCharge>,
    nodes: Vec<KeyNode>,
}

/// A scalar key is its own one node, so making, hashing or comparing it allocates nothing.
#[derive(Debug)]
enum KeyStore {
    Leaf(KeyNode),
    Tree(Rc<KeyArena>),
}

impl Clone for KeyStore {
    fn clone(&self) -> Self {
        match self {
            Self::Leaf(KeyNode::Int(value)) => Self::Leaf(KeyNode::Int(*value)),
            Self::Leaf(KeyNode::Fixed(value)) => Self::Leaf(KeyNode::Fixed(*value)),
            Self::Leaf(KeyNode::Bool(value)) => Self::Leaf(KeyNode::Bool(*value)),
            Self::Leaf(_) => unreachable!("a leaf store holds a scalar"),
            Self::Tree(arena) => Self::Tree(Rc::clone(arena)),
        }
    }
}

/// The structural identity of a hashable value. Children are held by index, so nothing recurses.
/// Map and Set nodes keep insertion order beside canonical order, so a rebuilt key keeps its order.
#[derive(Clone)]
pub struct MapKey {
    store: KeyStore,
    root: usize,
}

impl MapKey {
    pub fn of(value: &Value) -> Option<Self> {
        Self::try_of(value, |_| Ok::<_, std::convert::Infallible>(None)).unwrap()
    }

    pub fn try_of<E>(
        value: &Value,
        reserve: impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Option<Self>, E> {
        match value {
            Value::Int(value) => return Ok(Some(Self::leaf(KeyNode::Int(*value)))),
            Value::Fixed(value) => return Ok(Some(Self::leaf(KeyNode::Fixed(*value)))),
            Value::Bool(value) => return Ok(Some(Self::leaf(KeyNode::Bool(*value)))),
            Value::Str(_) | Value::Bytes(_) => {
                let storage = reserve(size_of::<KeyArena>() + size_of::<KeyNode>())?;
                let node = match value {
                    Value::Str(text) => KeyNode::Str(text.clone()),
                    Value::Bytes(bytes) => KeyNode::Bytes(bytes.clone()),
                    _ => unreachable!(),
                };
                return Ok(Some(Self::tree(vec![node], 0, storage)));
            }
            _ => {}
        }
        Self::build(BuildSource::Value(value), &reserve)
    }

    fn build<E>(
        source: BuildSource<'_>,
        reserve: &impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Option<Self>, E> {
        let mut storage = reserve(size_of::<KeyArena>())?;
        let mut build = KeyBuild {
            nodes: Vec::new(),
            roots: Vec::new(),
            work: vec![BuildStep::Visit(source)],
        };
        while let Some(step) = build.work.pop() {
            build.prepare(&step, &mut storage, reserve)?;
            match step {
                BuildStep::Visit(BuildSource::Value(value)) => {
                    if build.visit_value(value).is_none() {
                        return Ok(None);
                    }
                }
                BuildStep::Visit(BuildSource::Node(arena, node)) => build.visit_node(arena, node),
                BuildStep::Finish(shape) => build.finish(shape),
            }
        }
        let KeyBuild {
            nodes, mut roots, ..
        } = build;
        let root = roots.pop().expect("one root from one value");
        debug_assert!(roots.is_empty());
        Ok(Some(Self::tree(nodes, root, storage)))
    }

    const fn leaf(node: KeyNode) -> Self {
        Self {
            store: KeyStore::Leaf(node),
            root: 0,
        }
    }

    fn tree(nodes: Vec<KeyNode>, root: usize, storage: Option<MemoryCharge>) -> Self {
        Self {
            store: KeyStore::Tree(Rc::new(KeyArena {
                nodes,
                _storage: storage,
            })),
            root,
        }
    }

    fn nodes(&self) -> &[KeyNode] {
        match &self.store {
            KeyStore::Leaf(node) => std::slice::from_ref(node),
            KeyStore::Tree(arena) => &arena.nodes,
        }
    }

    pub fn to_value(&self) -> Value {
        self.try_to_value(|_| Ok::<_, std::convert::Infallible>(None))
            .unwrap()
    }

    pub fn try_to_value<E>(
        &self,
        reserve: impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Value, E> {
        enum Step {
            Visit(usize),
            Finish(usize),
        }

        let mut values = Vec::new();
        let mut work = vec![Step::Visit(self.root)];
        while let Some(step) = work.pop() {
            match step {
                Step::Visit(node) => match &self.nodes()[node] {
                    KeyNode::Int(value) => values.push(Value::Int(*value)),
                    KeyNode::Fixed(value) => values.push(Value::Fixed(*value)),
                    KeyNode::Str(value) => values.push(Value::Str(value.clone())),
                    KeyNode::Bytes(value) => values.push(Value::Bytes(value.clone())),
                    KeyNode::Bool(value) => values.push(Value::Bool(*value)),
                    KeyNode::Tuple(items)
                    | KeyNode::List(items)
                    | KeyNode::Deque(items)
                    | KeyNode::Struct(_, items)
                    | KeyNode::Enum(_, _, items) => {
                        work.push(Step::Finish(node));
                        for &item in items.iter().rev() {
                            work.push(Step::Visit(item));
                        }
                    }
                    KeyNode::Map { inserted, .. } => {
                        work.push(Step::Finish(node));
                        for &(_, value) in inserted.iter().rev() {
                            work.push(Step::Visit(value));
                        }
                    }
                    KeyNode::Set { inserted, .. } => {
                        let mut set = WzSet::try_with_capacity(inserted.len(), &reserve)?;
                        for &item in inserted {
                            set.make_mut().insert(self.detached_at(item, &reserve)?);
                        }
                        values.push(Value::Set(set));
                    }
                },
                Step::Finish(node) => {
                    let composite = self.finish_composite(node, &mut values, &reserve)?;
                    values.push(composite);
                }
            }
        }
        Ok(values.pop().expect("one value from one key"))
    }

    pub fn root_ref(&self) -> KeyRef<'_> {
        KeyRef {
            nodes: self.nodes(),
            root: self.root,
        }
    }

    fn detached_at<E>(
        &self,
        node: usize,
        reserve: &impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Self, E> {
        match &self.nodes()[node] {
            KeyNode::Int(value) => Ok(Self::leaf(KeyNode::Int(*value))),
            KeyNode::Fixed(value) => Ok(Self::leaf(KeyNode::Fixed(*value))),
            KeyNode::Bool(value) => Ok(Self::leaf(KeyNode::Bool(*value))),
            _ => Self::build(BuildSource::Node(self.nodes(), node), reserve)
                .map(|key| key.expect("a stored key is hashable")),
        }
    }

    fn finish_composite<E>(
        &self,
        node: usize,
        values: &mut Vec<Value>,
        reserve: &impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Value, E> {
        Ok(match &self.nodes()[node] {
            KeyNode::Tuple(items) if items.is_empty() => Value::Unit,
            KeyNode::Tuple(items) => Value::Tuple(Block::try_with(
                BLOCK_TUPLE,
                0,
                0,
                take_last(values, items.len()).into_iter(),
                reserve,
            )?),
            KeyNode::List(items) => {
                let items = take_last(values, items.len());
                let flat = items
                    .first()
                    .and_then(Scalar::of)
                    .filter(|&kind| items.iter().all(|item| Scalar::of(item) == Some(kind)));
                Value::List(WzList::try_from_values(items.into_iter(), flat, reserve)?)
            }
            KeyNode::Deque(items) => {
                let node =
                    Heap::reserve_with(items.len().saturating_mul(size_of::<Value>()), reserve)?;
                Value::Deque(node.fill(take_last(values, items.len()).into()))
            }
            KeyNode::Struct(id, fields) => Value::Struct(Block::try_with(
                BLOCK_STRUCT,
                *id,
                0,
                take_last(values, fields.len()).into_iter(),
                reserve,
            )?),
            KeyNode::Enum(id, variant, payload) => Value::Enum(Block::try_with(
                BLOCK_ENUM,
                *id,
                *variant,
                take_last(values, payload.len()).into_iter(),
                reserve,
            )?),
            KeyNode::Map { inserted, .. } => {
                let keys = inserted
                    .iter()
                    .map(|&(key, _)| self.detached_at(key, reserve))
                    .collect::<Result<Vec<_>, _>>()?;
                let pairs = keys.into_iter().zip(take_last(values, inserted.len()));
                Value::Map(WzMap::try_from_pairs(pairs, false, reserve)?.0)
            }
            _ => unreachable!("only composites are finished"),
        })
    }
}

impl PartialEq for MapKey {
    fn eq(&self, other: &Self) -> bool {
        compare_nodes(self.nodes(), self.root, other.nodes(), other.root) == Ordering::Equal
    }
}

impl Eq for MapKey {}

impl PartialOrd for MapKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MapKey {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_nodes(self.nodes(), self.root, other.nodes(), other.root)
    }
}

impl Hash for MapKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let nodes = self.nodes();
        let mut work = Vec::new();
        let mut next = Some(self.root);
        while let Some(node) = next.take().or_else(|| work.pop()) {
            let node = &nodes[node];
            kind(node).hash(state);
            match node {
                KeyNode::Int(value) => value.hash(state),
                KeyNode::Fixed(value) => value.hash(state),
                KeyNode::Str(value) => value.hash(state),
                KeyNode::Bytes(value) => value.hash(state),
                KeyNode::Bool(value) => value.hash(state),
                KeyNode::Tuple(items)
                | KeyNode::List(items)
                | KeyNode::Deque(items)
                | KeyNode::Set { sorted: items, .. } => hash_sequence(items, &mut work, state),
                KeyNode::Struct(id, fields) => {
                    id.hash(state);
                    fields.len().hash(state);
                    work.extend(fields.iter().rev());
                }
                KeyNode::Enum(id, variant, payload) => {
                    id.hash(state);
                    variant.hash(state);
                    payload.len().hash(state);
                    work.extend(payload.iter().rev());
                }
                KeyNode::Map { sorted, .. } => {
                    sorted.len().hash(state);
                    for &(key, value) in sorted.iter().rev() {
                        work.push(value);
                        work.push(key);
                    }
                }
            }
        }
    }
}

impl fmt::Debug for MapKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MapKey")
            .field("root", &self.root)
            .field("store", &self.store)
            .finish()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct KeyRef<'arena> {
    nodes: &'arena [KeyNode],
    root: usize,
}

impl<'arena> KeyRef<'arena> {
    pub fn view(self) -> KeyView<'arena> {
        match &self.nodes[self.root] {
            KeyNode::Int(value) => KeyView::Int(*value),
            KeyNode::Fixed(value) => KeyView::Fixed(*value),
            KeyNode::Str(value) => KeyView::Str(value),
            KeyNode::Bytes(value) => KeyView::Bytes(value),
            KeyNode::Bool(value) => KeyView::Bool(*value),
            KeyNode::Tuple(items) => KeyView::Tuple(items),
            KeyNode::List(items) => KeyView::List(items),
            KeyNode::Deque(items) => KeyView::Deque(items),
            KeyNode::Struct(id, fields) => KeyView::Struct(*id, fields),
            KeyNode::Enum(id, variant, payload) => KeyView::Enum(*id, *variant, payload),
            KeyNode::Map { inserted, .. } => KeyView::Map(inserted),
            KeyNode::Set { inserted, .. } => KeyView::Set(inserted),
        }
    }

    #[must_use]
    pub fn child(self, node: usize) -> Self {
        Self {
            nodes: self.nodes,
            root: node,
        }
    }
}

#[derive(Debug)]
pub enum KeyView<'arena> {
    Int(i64),
    Fixed(FixedInt),
    Str(&'arena str),
    Bytes(&'arena WzBytes),
    Bool(bool),
    Tuple(&'arena [usize]),
    List(&'arena [usize]),
    Deque(&'arena [usize]),
    Struct(u32, &'arena [usize]),
    Enum(u32, u32, &'arena [usize]),
    Map(&'arena [(usize, usize)]),
    Set(&'arena [usize]),
}

enum BuildSource<'value> {
    Value(&'value Value),
    Node(&'value [KeyNode], usize),
}

#[derive(Clone, Copy)]
enum BuildShape {
    Tuple(usize),
    List(usize),
    Deque(usize),
    Struct(u32, usize),
    Enum(u32, u32, usize),
    Map(usize),
    Set(usize),
}

enum BuildStep<'source> {
    Visit(BuildSource<'source>),
    Finish(BuildShape),
}

struct KeyBuild<'source> {
    nodes: Vec<KeyNode>,
    roots: Vec<usize>,
    work: Vec<BuildStep<'source>>,
}

impl<'source> KeyBuild<'source> {
    fn prepare<E>(
        &mut self,
        step: &BuildStep<'_>,
        storage: &mut Option<MemoryCharge>,
        reserve: &impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<(), E> {
        let (count, indices) = match step {
            BuildStep::Visit(BuildSource::Value(Value::List(items))) if items.flat().is_some() => {
                (items.len(), 0)
            }
            BuildStep::Finish(shape) => (
                1,
                match *shape {
                    BuildShape::Map(n) => n.saturating_mul(4),
                    BuildShape::Set(n) => n.saturating_mul(2),
                    BuildShape::Tuple(n)
                    | BuildShape::List(n)
                    | BuildShape::Deque(n)
                    | BuildShape::Struct(_, n)
                    | BuildShape::Enum(_, _, n) => n,
                },
            ),
            BuildStep::Visit(_) => (1, 0),
        };
        let required = self.nodes.len().saturating_add(count);
        let current = self.nodes.capacity();
        let growth = if required > current {
            required.max(current.saturating_mul(2)).max(4) - current
        } else {
            0
        };
        if let Some(storage) = storage
            && (growth != 0 || indices != 0)
        {
            let bytes = growth
                .saturating_mul(size_of::<KeyNode>())
                .saturating_add(indices.saturating_mul(size_of::<usize>()));
            storage.extend(reserve(bytes)?.expect("a key stays in its execution"));
        }
        if growth != 0 {
            self.nodes
                .reserve_exact(current + growth - self.nodes.len());
        }
        Ok(())
    }

    fn visit_value(&mut self, value: &'source Value) -> Option<()> {
        match value {
            Value::Int(value) => self.add(KeyNode::Int(*value)),
            Value::Fixed(value) => self.add(KeyNode::Fixed(*value)),
            Value::Str(value) => self.add(KeyNode::Str(value.clone())),
            Value::Bytes(value) => self.add(KeyNode::Bytes(value.clone())),
            Value::Bool(value) => self.add(KeyNode::Bool(*value)),
            Value::Unit => self.add(KeyNode::Tuple(Vec::new())),
            Value::Tuple(values) => self.push_values(BuildShape::Tuple(values.len()), values),
            Value::List(values) if values.flat().is_some() => {
                for item in values.iter() {
                    let node = match &*item {
                        Value::Int(value) => KeyNode::Int(*value),
                        Value::Fixed(value) => KeyNode::Fixed(*value),
                        Value::Bool(value) => KeyNode::Bool(*value),
                        other => unreachable!("{other:?} is not a hashable scalar"),
                    };
                    self.add(node);
                }
                self.work
                    .push(BuildStep::Finish(BuildShape::List(values.len())));
            }
            Value::List(values) => {
                self.push_values(BuildShape::List(values.len()), values.general());
            }
            // A `Heap` derives no `Hash`, so it never reaches a key.
            Value::Heap(_) => unreachable!("a Heap is not a map key"),
            Value::Deque(values) => {
                self.work
                    .push(BuildStep::Finish(BuildShape::Deque(values.len())));
                for value in values.iter().rev() {
                    self.work.push(BuildStep::Visit(BuildSource::Value(value)));
                }
            }
            Value::Struct(fields) => {
                self.push_values(BuildShape::Struct(fields.id(), fields.len()), fields);
            }
            Value::Enum(payload) => self.push_values(
                BuildShape::Enum(payload.id(), payload.variant(), payload.len()),
                payload,
            ),
            Value::Map(map) => {
                self.work
                    .push(BuildStep::Finish(BuildShape::Map(map.len())));
                for (key, value) in map.iter().rev() {
                    self.work.push(BuildStep::Visit(BuildSource::Value(value)));
                    self.work
                        .push(BuildStep::Visit(BuildSource::Node(key.nodes(), key.root)));
                }
            }
            Value::Set(set) => {
                self.work
                    .push(BuildStep::Finish(BuildShape::Set(set.len())));
                for key in set.iter().rev() {
                    self.work
                        .push(BuildStep::Visit(BuildSource::Node(key.nodes(), key.root)));
                }
            }
            Value::Float(_)
            | Value::Raw(_)
            | Value::Fn(_)
            | Value::Callback(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(..)
            | Value::Closure(_)
            | Value::Task(_)
            | Value::Host(_)
            | Value::Chan(_)
            | Value::Secret(_)
            | Value::Fault(_) => return None,
        }
        Some(())
    }

    fn add(&mut self, node: KeyNode) {
        self.roots.push(self.nodes.len());
        self.nodes.push(node);
    }

    fn push_values(&mut self, shape: BuildShape, values: &'source [Value]) {
        self.work.push(BuildStep::Finish(shape));
        for value in values.iter().rev() {
            self.work.push(BuildStep::Visit(BuildSource::Value(value)));
        }
    }

    fn visit_node(&mut self, arena: &'source [KeyNode], node: usize) {
        match &arena[node] {
            KeyNode::Int(value) => self.add(KeyNode::Int(*value)),
            KeyNode::Fixed(value) => self.add(KeyNode::Fixed(*value)),
            KeyNode::Str(value) => self.add(KeyNode::Str(value.clone())),
            KeyNode::Bytes(value) => self.add(KeyNode::Bytes(value.clone())),
            KeyNode::Bool(value) => self.add(KeyNode::Bool(*value)),
            KeyNode::Tuple(items) => self.push_nodes(BuildShape::Tuple(items.len()), arena, items),
            KeyNode::List(items) => self.push_nodes(BuildShape::List(items.len()), arena, items),
            KeyNode::Deque(items) => self.push_nodes(BuildShape::Deque(items.len()), arena, items),
            KeyNode::Struct(id, fields) => {
                self.push_nodes(BuildShape::Struct(*id, fields.len()), arena, fields);
            }
            KeyNode::Enum(id, variant, payload) => {
                self.push_nodes(
                    BuildShape::Enum(*id, *variant, payload.len()),
                    arena,
                    payload,
                );
            }
            KeyNode::Map { inserted, .. } => {
                self.work
                    .push(BuildStep::Finish(BuildShape::Map(inserted.len())));
                for &(key, value) in inserted.iter().rev() {
                    self.work
                        .push(BuildStep::Visit(BuildSource::Node(arena, value)));
                    self.work
                        .push(BuildStep::Visit(BuildSource::Node(arena, key)));
                }
            }
            KeyNode::Set { inserted, .. } => {
                self.push_nodes(BuildShape::Set(inserted.len()), arena, inserted);
            }
        }
    }

    fn finish(&mut self, shape: BuildShape) {
        let node = match shape {
            BuildShape::Tuple(count) => KeyNode::Tuple(take_last(&mut self.roots, count)),
            BuildShape::List(count) => KeyNode::List(take_last(&mut self.roots, count)),
            BuildShape::Deque(count) => KeyNode::Deque(take_last(&mut self.roots, count)),
            BuildShape::Struct(id, count) => KeyNode::Struct(id, take_last(&mut self.roots, count)),
            BuildShape::Enum(id, variant, count) => {
                KeyNode::Enum(id, variant, take_last(&mut self.roots, count))
            }
            BuildShape::Map(count) => self.map_node(count),
            BuildShape::Set(count) => self.set_node(count),
        };
        self.add(node);
    }

    fn map_node(&mut self, count: usize) -> KeyNode {
        let values = take_last(&mut self.roots, count * 2);
        let (pairs, _) = values.as_chunks::<2>();
        let inserted: Vec<_> = pairs.iter().map(|pair| (pair[0], pair[1])).collect();
        let mut sorted = inserted.clone();
        let nodes = &self.nodes;
        sorted.sort_by(|(left_key, left_value), (right_key, right_value)| {
            compare_nodes(nodes, *left_key, nodes, *right_key)
                .then_with(|| compare_nodes(nodes, *left_value, nodes, *right_value))
        });
        KeyNode::Map { sorted, inserted }
    }

    fn set_node(&mut self, count: usize) -> KeyNode {
        let inserted = take_last(&mut self.roots, count);
        let mut sorted = inserted.clone();
        let nodes = &self.nodes;
        sorted.sort_by(|left, right| compare_nodes(nodes, *left, nodes, *right));
        KeyNode::Set { sorted, inserted }
    }

    fn push_nodes(&mut self, shape: BuildShape, arena: &'source [KeyNode], items: &[usize]) {
        self.work.push(BuildStep::Finish(shape));
        for &item in items.iter().rev() {
            self.work
                .push(BuildStep::Visit(BuildSource::Node(arena, item)));
        }
    }
}

enum CompareStep<'arena> {
    Nodes(&'arena [KeyNode], usize, &'arena [KeyNode], usize),
    Lengths(usize, usize),
}

fn take_last<T>(items: &mut Vec<T>, count: usize) -> Vec<T> {
    items.split_off(items.len() - count)
}

fn compare_nodes(
    left: &[KeyNode],
    left_node: usize,
    right: &[KeyNode],
    right_node: usize,
) -> Ordering {
    let mut work = Vec::new();
    let mut next = Some(CompareStep::Nodes(left, left_node, right, right_node));
    while let Some(step) = next.take().or_else(|| work.pop()) {
        let ordering = match step {
            CompareStep::Lengths(left, right) => left.cmp(&right),
            CompareStep::Nodes(left, left_node, right, right_node) => {
                compare_pair(&mut work, left, &left[left_node], right, &right[right_node])
            }
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn kind(node: &KeyNode) -> u8 {
    match node {
        KeyNode::Int(_) => 0,
        KeyNode::Str(_) => 1,
        KeyNode::Bool(_) => 2,
        KeyNode::Tuple(_) => 3,
        KeyNode::List(_) => 4,
        KeyNode::Deque(_) => 5,
        KeyNode::Struct(..) => 6,
        KeyNode::Enum(..) => 7,
        KeyNode::Map { .. } => 8,
        KeyNode::Set { .. } => 9,
        KeyNode::Fixed(_) => 10,
        KeyNode::Bytes(_) => 11,
    }
}

fn hash_sequence<H: Hasher>(items: &[usize], work: &mut Vec<usize>, state: &mut H) {
    items.len().hash(state);
    work.extend(items.iter().rev());
}

fn compare_pair<'arena>(
    work: &mut Vec<CompareStep<'arena>>,
    left: &'arena [KeyNode],
    left_node: &KeyNode,
    right: &'arena [KeyNode],
    right_node: &KeyNode,
) -> Ordering {
    let by_kind = kind(left_node).cmp(&kind(right_node));
    if by_kind != Ordering::Equal {
        return by_kind;
    }
    match (left_node, right_node) {
        (KeyNode::Int(left), KeyNode::Int(right)) => left.cmp(right),
        (KeyNode::Fixed(left), KeyNode::Fixed(right)) => left.compare(*right),
        (KeyNode::Str(left), KeyNode::Str(right)) => left.cmp(right),
        (KeyNode::Bytes(left), KeyNode::Bytes(right)) => left.cmp(right),
        (KeyNode::Bool(left), KeyNode::Bool(right)) => left.cmp(right),
        (KeyNode::Tuple(left_items), KeyNode::Tuple(right_items))
        | (KeyNode::List(left_items), KeyNode::List(right_items))
        | (KeyNode::Deque(left_items), KeyNode::Deque(right_items))
        | (
            KeyNode::Set {
                sorted: left_items, ..
            },
            KeyNode::Set {
                sorted: right_items,
                ..
            },
        ) => {
            push_sequence(work, left, left_items, right, right_items);
            Ordering::Equal
        }
        (KeyNode::Struct(left_id, left_fields), KeyNode::Struct(right_id, right_fields)) => {
            left_id.cmp(right_id).then_with(|| {
                push_sequence(work, left, left_fields, right, right_fields);
                Ordering::Equal
            })
        }
        (
            KeyNode::Enum(left_id, left_variant, left_payload),
            KeyNode::Enum(right_id, right_variant, right_payload),
        ) => left_id
            .cmp(right_id)
            .then_with(|| left_variant.cmp(right_variant))
            .then_with(|| {
                push_sequence(work, left, left_payload, right, right_payload);
                Ordering::Equal
            }),
        (
            KeyNode::Map {
                sorted: left_entries,
                ..
            },
            KeyNode::Map {
                sorted: right_entries,
                ..
            },
        ) => {
            work.push(CompareStep::Lengths(
                left_entries.len(),
                right_entries.len(),
            ));
            for (&(left_key, left_value), &(right_key, right_value)) in
                left_entries.iter().zip(right_entries).rev()
            {
                work.push(CompareStep::Nodes(left, left_value, right, right_value));
                work.push(CompareStep::Nodes(left, left_key, right, right_key));
            }
            Ordering::Equal
        }
        _ => unreachable!("equal key kinds have equal shapes"),
    }
}

fn push_sequence<'arena>(
    work: &mut Vec<CompareStep<'arena>>,
    left: &'arena [KeyNode],
    left_items: &[usize],
    right: &'arena [KeyNode],
    right_items: &[usize],
) {
    work.push(CompareStep::Lengths(left_items.len(), right_items.len()));
    for (&left_node, &right_node) in left_items.iter().zip(right_items).rev() {
        work.push(CompareStep::Nodes(left, left_node, right, right_node));
    }
}
