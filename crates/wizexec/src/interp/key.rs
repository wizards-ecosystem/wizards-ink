use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use wizir::ids::{EnumId, StructId};
use wizir::numeric::FixedInt;

use super::value::{Heap, Value, WzBytes, WzList, WzMap, WzSet, WzString};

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
        let leaf = match value {
            Value::Int(value) => KeyNode::Int(*value),
            Value::Fixed(value) => KeyNode::Fixed(*value),
            Value::Bool(value) => KeyNode::Bool(*value),
            // A text key keeps one shared node, so copying the key copies no counted text.
            Value::Str(value) => return Some(Self::shared(KeyNode::Str(value.clone()))),
            Value::Bytes(value) => return Some(Self::shared(KeyNode::Bytes(value.clone()))),
            _ => return Self::built(value),
        };
        Some(Self::leaf(leaf))
    }

    const fn leaf(node: KeyNode) -> Self {
        Self {
            store: KeyStore::Leaf(node),
            root: 0,
        }
    }

    fn shared(node: KeyNode) -> Self {
        Self {
            store: KeyStore::Tree(Rc::new(KeyArena { nodes: vec![node] })),
            root: 0,
        }
    }

    fn built(value: &Value) -> Option<Self> {
        let mut build = KeyBuild {
            nodes: Vec::new(),
            roots: Vec::new(),
            work: vec![BuildStep::Visit(BuildSource::Value(value))],
        };
        while let Some(step) = build.work.pop() {
            match step {
                BuildStep::Visit(BuildSource::Value(value)) => build.visit_value(value)?,
                BuildStep::Visit(BuildSource::Node(arena, node)) => build.visit_node(arena, node),
                BuildStep::Finish(shape) => build.finish(shape),
            }
        }
        let KeyBuild {
            nodes, mut roots, ..
        } = build;
        let root = roots.pop().expect("one root from one value");
        debug_assert!(roots.is_empty());
        Some(Self {
            store: KeyStore::Tree(Rc::new(KeyArena { nodes })),
            root,
        })
    }

    fn nodes(&self) -> &[KeyNode] {
        match &self.store {
            KeyStore::Leaf(node) => std::slice::from_ref(node),
            KeyStore::Tree(arena) => &arena.nodes,
        }
    }

    pub fn to_value(&self) -> Value {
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
                        let mut set = WzSet::default();
                        for &item in inserted {
                            set.insert(self.detached_at(item));
                        }
                        values.push(Value::Set(Heap::new(set)));
                    }
                },
                Step::Finish(node) => {
                    let composite = self.finish_composite(node, &mut values);
                    values.push(composite);
                }
            }
        }
        values.pop().expect("one value from one key")
    }

    pub fn root_ref(&self) -> KeyRef<'_> {
        KeyRef {
            nodes: self.nodes(),
            root: self.root,
        }
    }

    #[must_use]
    fn detached_at(&self, node: usize) -> Self {
        match &self.nodes()[node] {
            KeyNode::Int(value) => return Self::leaf(KeyNode::Int(*value)),
            KeyNode::Fixed(value) => return Self::leaf(KeyNode::Fixed(*value)),
            KeyNode::Bool(value) => return Self::leaf(KeyNode::Bool(*value)),
            _ => {}
        }
        let mut reachable = HashSet::new();
        let mut work = vec![node];
        while let Some(current) = work.pop() {
            if !reachable.insert(current) {
                continue;
            }
            push_children(&self.nodes()[current], &mut work);
        }

        let mut order: Vec<_> = reachable.into_iter().collect();
        order.sort_unstable();
        let mut remap = HashMap::with_capacity(order.len());
        let mut nodes = Vec::with_capacity(order.len());
        for old in order {
            let new = nodes.len();
            nodes.push(remap_node(&self.nodes()[old], &remap));
            remap.insert(old, new);
        }
        let root = remap[&node];
        Self {
            store: KeyStore::Tree(Rc::new(KeyArena { nodes })),
            root,
        }
    }

    fn finish_composite(&self, node: usize, values: &mut Vec<Value>) -> Value {
        match &self.nodes()[node] {
            KeyNode::Tuple(items) if items.is_empty() => Value::Unit,
            KeyNode::Tuple(items) => Value::new_tuple(take_last(values, items.len())),
            KeyNode::List(items) => Value::List(WzList::new(take_last(values, items.len()))),
            KeyNode::Deque(items) => Value::Deque(Heap::new(take_last(values, items.len()).into())),
            KeyNode::Struct(id, fields) => {
                let fields = take_last(values, fields.len());
                Value::new_struct(StructId(*id), fields)
            }
            KeyNode::Enum(id, variant, payload) => {
                let payload = take_last(values, payload.len());
                Value::new_enum(EnumId(*id), *variant, payload)
            }
            KeyNode::Map { inserted, .. } => {
                let entry_values = take_last(values, inserted.len());
                let mut map = WzMap::default();
                for ((key, _), value) in inserted.iter().zip(entry_values) {
                    let _ = map.insert(self.detached_at(*key), value);
                }
                Value::Map(Heap::new(map))
            }
            KeyNode::Int(_)
            | KeyNode::Fixed(_)
            | KeyNode::Str(_)
            | KeyNode::Bytes(_)
            | KeyNode::Bool(_)
            | KeyNode::Set { .. } => {
                unreachable!("only composites are finished")
            }
        }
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

fn push_children(node: &KeyNode, work: &mut Vec<usize>) {
    match node {
        KeyNode::Tuple(items)
        | KeyNode::List(items)
        | KeyNode::Deque(items)
        | KeyNode::Struct(_, items)
        | KeyNode::Enum(_, _, items) => work.extend(items),
        KeyNode::Map { inserted, .. } => {
            for &(key, value) in inserted {
                work.push(key);
                work.push(value);
            }
        }
        KeyNode::Set { inserted, .. } => work.extend(inserted),
        KeyNode::Int(_)
        | KeyNode::Fixed(_)
        | KeyNode::Str(_)
        | KeyNode::Bytes(_)
        | KeyNode::Bool(_) => {}
    }
}

fn remap_node(node: &KeyNode, remap: &HashMap<usize, usize>) -> KeyNode {
    let at = |old: &usize| {
        *remap
            .get(old)
            .expect("key children are stored before their parent")
    };
    match node {
        KeyNode::Int(value) => KeyNode::Int(*value),
        KeyNode::Fixed(value) => KeyNode::Fixed(*value),
        KeyNode::Str(value) => KeyNode::Str(value.clone()),
        KeyNode::Bytes(value) => KeyNode::Bytes(value.clone()),
        KeyNode::Bool(value) => KeyNode::Bool(*value),
        KeyNode::Tuple(items) => KeyNode::Tuple(items.iter().map(at).collect()),
        KeyNode::List(items) => KeyNode::List(items.iter().map(at).collect()),
        KeyNode::Deque(items) => KeyNode::Deque(items.iter().map(at).collect()),
        KeyNode::Struct(id, fields) => KeyNode::Struct(*id, fields.iter().map(at).collect()),
        KeyNode::Enum(id, variant, payload) => {
            KeyNode::Enum(*id, *variant, payload.iter().map(at).collect())
        }
        KeyNode::Map { sorted, inserted } => KeyNode::Map {
            sorted: sorted
                .iter()
                .map(|(key, value)| (at(key), at(value)))
                .collect(),
            inserted: inserted
                .iter()
                .map(|(key, value)| (at(key), at(value)))
                .collect(),
        },
        KeyNode::Set { sorted, inserted } => KeyNode::Set {
            sorted: sorted.iter().map(at).collect(),
            inserted: inserted.iter().map(at).collect(),
        },
    }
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
