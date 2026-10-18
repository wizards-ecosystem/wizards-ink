use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::check::types::{EnumId, StructId};
use crate::numeric::FixedInt;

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

/// The structural identity of any value whose type implements `Hash`.
///
/// Nodes refer to children by index so every key operation uses explicit work
/// rather than the host stack. Map and Set nodes retain insertion order beside
/// their canonical order because reconstructing a key must not reorder it.
#[derive(Clone)]
pub struct MapKey {
    arena: Rc<KeyArena>,
    root: usize,
}

impl MapKey {
    pub fn of(value: &Value) -> Option<MapKey> {
        enum Source<'a> {
            Value(&'a Value),
            Node(&'a KeyArena, usize),
        }

        enum Shape {
            Tuple(usize),
            List(usize),
            Deque(usize),
            Struct(u32, usize),
            Enum(u32, u32, usize),
            Map(usize),
            Set(usize),
        }

        enum Step<'a> {
            Visit(Source<'a>),
            Finish(Shape),
        }

        fn add(nodes: &mut Vec<KeyNode>, roots: &mut Vec<usize>, node: KeyNode) {
            roots.push(nodes.len());
            nodes.push(node);
        }

        fn children(roots: &mut Vec<usize>, count: usize) -> Vec<usize> {
            roots.split_off(roots.len() - count)
        }

        let mut nodes = Vec::new();
        let mut roots = Vec::new();
        let mut work = vec![Step::Visit(Source::Value(value))];
        while let Some(step) = work.pop() {
            match step {
                Step::Visit(Source::Value(value)) => match value {
                    Value::Int(value) => add(&mut nodes, &mut roots, KeyNode::Int(*value)),
                    Value::Fixed(value) => add(&mut nodes, &mut roots, KeyNode::Fixed(*value)),
                    Value::Str(value) => add(&mut nodes, &mut roots, KeyNode::Str(value.clone())),
                    Value::Bytes(value) => {
                        add(&mut nodes, &mut roots, KeyNode::Bytes(value.clone()))
                    }
                    Value::Bool(value) => add(&mut nodes, &mut roots, KeyNode::Bool(*value)),
                    Value::Unit => add(&mut nodes, &mut roots, KeyNode::Tuple(Vec::new())),
                    Value::Tuple(values) => {
                        work.push(Step::Finish(Shape::Tuple(values.len())));
                        for value in values.iter().rev() {
                            work.push(Step::Visit(Source::Value(value)));
                        }
                    }
                    Value::List(values) => {
                        work.push(Step::Finish(Shape::List(values.len())));
                        for value in values.iter().rev() {
                            work.push(Step::Visit(Source::Value(value)));
                        }
                    }
                    // A `Heap` derives no `Hash`, so it never reaches a key.
                    Value::Heap(_) => unreachable!("a Heap is not a map key"),
                    Value::Deque(values) => {
                        work.push(Step::Finish(Shape::Deque(values.len())));
                        for value in values.iter().rev() {
                            work.push(Step::Visit(Source::Value(value)));
                        }
                    }
                    Value::Struct { id, fields } => {
                        work.push(Step::Finish(Shape::Struct(id.0, fields.len())));
                        for value in fields.iter().rev() {
                            work.push(Step::Visit(Source::Value(value)));
                        }
                    }
                    Value::Enum {
                        id,
                        variant,
                        payload,
                    } => {
                        work.push(Step::Finish(Shape::Enum(id.0, *variant, payload.len())));
                        for value in payload.iter().rev() {
                            work.push(Step::Visit(Source::Value(value)));
                        }
                    }
                    Value::Map(map) => {
                        work.push(Step::Finish(Shape::Map(map.len())));
                        for (key, value) in map.iter().rev() {
                            work.push(Step::Visit(Source::Value(value)));
                            work.push(Step::Visit(Source::Node(&key.arena, key.root)));
                        }
                    }
                    Value::Set(set) => {
                        work.push(Step::Finish(Shape::Set(set.len())));
                        for key in set.iter().rev() {
                            work.push(Step::Visit(Source::Node(&key.arena, key.root)));
                        }
                    }
                    Value::Float(_)
                    | Value::Raw(_)
                    | Value::Fn(_)
                    | Value::Builtin(_)
                    | Value::StructCtor(_)
                    | Value::VariantCtor(..)
                    | Value::Closure(_)
                    | Value::Task(_)
                    | Value::Chan(_) => return None,
                },
                Step::Visit(Source::Node(arena, root)) => match &arena.nodes[root] {
                    KeyNode::Int(value) => add(&mut nodes, &mut roots, KeyNode::Int(*value)),
                    KeyNode::Fixed(value) => add(&mut nodes, &mut roots, KeyNode::Fixed(*value)),
                    KeyNode::Str(value) => add(&mut nodes, &mut roots, KeyNode::Str(value.clone())),
                    KeyNode::Bytes(value) => {
                        add(&mut nodes, &mut roots, KeyNode::Bytes(value.clone()))
                    }
                    KeyNode::Bool(value) => add(&mut nodes, &mut roots, KeyNode::Bool(*value)),
                    KeyNode::Tuple(values) => {
                        work.push(Step::Finish(Shape::Tuple(values.len())));
                        for &value in values.iter().rev() {
                            work.push(Step::Visit(Source::Node(arena, value)));
                        }
                    }
                    KeyNode::List(values) => {
                        work.push(Step::Finish(Shape::List(values.len())));
                        for &value in values.iter().rev() {
                            work.push(Step::Visit(Source::Node(arena, value)));
                        }
                    }
                    KeyNode::Deque(values) => {
                        work.push(Step::Finish(Shape::Deque(values.len())));
                        for &value in values.iter().rev() {
                            work.push(Step::Visit(Source::Node(arena, value)));
                        }
                    }
                    KeyNode::Struct(id, fields) => {
                        work.push(Step::Finish(Shape::Struct(*id, fields.len())));
                        for &field in fields.iter().rev() {
                            work.push(Step::Visit(Source::Node(arena, field)));
                        }
                    }
                    KeyNode::Enum(id, variant, payload) => {
                        work.push(Step::Finish(Shape::Enum(*id, *variant, payload.len())));
                        for &value in payload.iter().rev() {
                            work.push(Step::Visit(Source::Node(arena, value)));
                        }
                    }
                    KeyNode::Map { inserted, .. } => {
                        work.push(Step::Finish(Shape::Map(inserted.len())));
                        for &(key, value) in inserted.iter().rev() {
                            work.push(Step::Visit(Source::Node(arena, value)));
                            work.push(Step::Visit(Source::Node(arena, key)));
                        }
                    }
                    KeyNode::Set { inserted, .. } => {
                        work.push(Step::Finish(Shape::Set(inserted.len())));
                        for &value in inserted.iter().rev() {
                            work.push(Step::Visit(Source::Node(arena, value)));
                        }
                    }
                },
                Step::Finish(shape) => match shape {
                    Shape::Tuple(count) => {
                        let values = children(&mut roots, count);
                        add(&mut nodes, &mut roots, KeyNode::Tuple(values));
                    }
                    Shape::List(count) => {
                        let values = children(&mut roots, count);
                        add(&mut nodes, &mut roots, KeyNode::List(values));
                    }
                    Shape::Deque(count) => {
                        let values = children(&mut roots, count);
                        add(&mut nodes, &mut roots, KeyNode::Deque(values));
                    }
                    Shape::Struct(id, count) => {
                        let fields = children(&mut roots, count);
                        add(&mut nodes, &mut roots, KeyNode::Struct(id, fields));
                    }
                    Shape::Enum(id, variant, count) => {
                        let payload = children(&mut roots, count);
                        add(&mut nodes, &mut roots, KeyNode::Enum(id, variant, payload));
                    }
                    Shape::Map(count) => {
                        let values = children(&mut roots, count * 2);
                        let (pairs, _) = values.as_chunks::<2>();
                        let inserted: Vec<_> =
                            pairs.iter().map(|pair| (pair[0], pair[1])).collect();
                        let mut sorted = inserted.clone();
                        sorted.sort_by(|(left_key, left_value), (right_key, right_value)| {
                            compare_nodes(&nodes, *left_key, &nodes, *right_key).then_with(|| {
                                compare_nodes(&nodes, *left_value, &nodes, *right_value)
                            })
                        });
                        add(&mut nodes, &mut roots, KeyNode::Map { sorted, inserted });
                    }
                    Shape::Set(count) => {
                        let inserted = children(&mut roots, count);
                        let mut sorted = inserted.clone();
                        sorted.sort_by(|left, right| compare_nodes(&nodes, *left, &nodes, *right));
                        add(&mut nodes, &mut roots, KeyNode::Set { sorted, inserted });
                    }
                },
            }
        }
        let root = roots.pop().expect("one root from one value");
        debug_assert!(roots.is_empty());
        Some(MapKey {
            arena: Rc::new(KeyArena { nodes }),
            root,
        })
    }

    pub fn to_value(&self) -> Value {
        enum Step {
            Visit(usize),
            Finish(usize),
        }

        fn children(values: &mut Vec<Value>, count: usize) -> Vec<Value> {
            values.split_off(values.len() - count)
        }

        let mut values = Vec::new();
        let mut work = vec![Step::Visit(self.root)];
        while let Some(step) = work.pop() {
            match step {
                Step::Visit(root) => match &self.arena.nodes[root] {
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
                        work.push(Step::Finish(root));
                        for &item in items.iter().rev() {
                            work.push(Step::Visit(item));
                        }
                    }
                    KeyNode::Map { inserted, .. } => {
                        work.push(Step::Finish(root));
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
                Step::Finish(root) => match &self.arena.nodes[root] {
                    KeyNode::Tuple(items) => {
                        let items = children(&mut values, items.len());
                        values.push(Value::Tuple(Heap::new(items)));
                    }
                    KeyNode::List(items) => {
                        let items = children(&mut values, items.len());
                        values.push(Value::List(WzList::new(items)));
                    }
                    KeyNode::Deque(items) => {
                        let items = children(&mut values, items.len());
                        values.push(Value::Deque(Heap::new(items.into())));
                    }
                    KeyNode::Struct(id, fields) => {
                        let fields = children(&mut values, fields.len());
                        values.push(Value::Struct {
                            id: StructId(*id),
                            fields: Heap::new(fields),
                        });
                    }
                    KeyNode::Enum(id, variant, payload) => {
                        let payload = children(&mut values, payload.len());
                        values.push(Value::Enum {
                            id: EnumId(*id),
                            variant: *variant,
                            payload: Heap::new(payload),
                        });
                    }
                    KeyNode::Map { inserted, .. } => {
                        let entry_values = children(&mut values, inserted.len());
                        let mut map = WzMap::default();
                        for ((key, _), value) in inserted.iter().zip(entry_values) {
                            let _ = map.insert(self.detached_at(*key), value);
                        }
                        values.push(Value::Map(Heap::new(map)));
                    }
                    KeyNode::Int(_)
                    | KeyNode::Fixed(_)
                    | KeyNode::Str(_)
                    | KeyNode::Bytes(_)
                    | KeyNode::Bool(_)
                    | KeyNode::Set { .. } => {
                        unreachable!("only composites are finished")
                    }
                },
            }
        }
        values.pop().expect("one value from one key")
    }

    fn detached_at(&self, root: usize) -> MapKey {
        let mut reachable = HashSet::new();
        let mut work = vec![root];
        while let Some(current) = work.pop() {
            if !reachable.insert(current) {
                continue;
            }
            push_children(&self.arena.nodes[current], &mut work);
        }

        let mut order: Vec<_> = reachable.into_iter().collect();
        order.sort_unstable();
        let mut remap = HashMap::with_capacity(order.len());
        let mut nodes = Vec::with_capacity(order.len());
        for old in order {
            let new = nodes.len();
            nodes.push(remap_node(&self.arena.nodes[old], &remap));
            remap.insert(old, new);
        }
        let root = remap[&root];
        MapKey {
            arena: Rc::new(KeyArena { nodes }),
            root,
        }
    }

    pub(crate) fn root_ref(&self) -> KeyRef<'_> {
        KeyRef {
            arena: &self.arena,
            root: self.root,
        }
    }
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

impl PartialEq for MapKey {
    fn eq(&self, other: &MapKey) -> bool {
        compare_nodes(&self.arena.nodes, self.root, &other.arena.nodes, other.root)
            == Ordering::Equal
    }
}

impl Eq for MapKey {}

impl PartialOrd for MapKey {
    fn partial_cmp(&self, other: &MapKey) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MapKey {
    fn cmp(&self, other: &MapKey) -> Ordering {
        compare_nodes(&self.arena.nodes, self.root, &other.arena.nodes, other.root)
    }
}

impl Hash for MapKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut work = vec![self.root];
        while let Some(root) = work.pop() {
            match &self.arena.nodes[root] {
                KeyNode::Int(value) => {
                    0_u8.hash(state);
                    value.hash(state);
                }
                KeyNode::Fixed(value) => {
                    10_u8.hash(state);
                    value.hash(state);
                }
                KeyNode::Str(value) => {
                    1_u8.hash(state);
                    value.hash(state);
                }
                KeyNode::Bytes(value) => {
                    11_u8.hash(state);
                    value.hash(state);
                }
                KeyNode::Bool(value) => {
                    2_u8.hash(state);
                    value.hash(state);
                }
                KeyNode::Tuple(items) => hash_sequence(3, items, &mut work, state),
                KeyNode::List(items) => hash_sequence(4, items, &mut work, state),
                KeyNode::Deque(items) => hash_sequence(5, items, &mut work, state),
                KeyNode::Struct(id, fields) => {
                    6_u8.hash(state);
                    id.hash(state);
                    fields.len().hash(state);
                    work.extend(fields.iter().rev());
                }
                KeyNode::Enum(id, variant, payload) => {
                    7_u8.hash(state);
                    id.hash(state);
                    variant.hash(state);
                    payload.len().hash(state);
                    work.extend(payload.iter().rev());
                }
                KeyNode::Map { sorted, .. } => {
                    8_u8.hash(state);
                    sorted.len().hash(state);
                    for &(key, value) in sorted.iter().rev() {
                        work.push(value);
                        work.push(key);
                    }
                }
                KeyNode::Set { sorted, .. } => hash_sequence(9, sorted, &mut work, state),
            }
        }
    }
}

fn hash_sequence<H: Hasher>(tag: u8, items: &[usize], work: &mut Vec<usize>, state: &mut H) {
    tag.hash(state);
    items.len().hash(state);
    work.extend(items.iter().rev());
}

impl fmt::Debug for MapKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapKey")
            .field("root", &self.root)
            .field("nodes", &self.arena.nodes)
            .finish()
    }
}

fn compare_nodes(
    left: &[KeyNode],
    left_root: usize,
    right: &[KeyNode],
    right_root: usize,
) -> Ordering {
    enum Step<'a> {
        Nodes(&'a [KeyNode], usize, &'a [KeyNode], usize),
        Lengths(usize, usize),
    }

    fn sequence<'a>(
        work: &mut Vec<Step<'a>>,
        left: &'a [KeyNode],
        left_items: &[usize],
        right: &'a [KeyNode],
        right_items: &[usize],
    ) {
        work.push(Step::Lengths(left_items.len(), right_items.len()));
        for (&left_root, &right_root) in left_items.iter().zip(right_items).rev() {
            work.push(Step::Nodes(left, left_root, right, right_root));
        }
    }

    let mut work = vec![Step::Nodes(left, left_root, right, right_root)];
    while let Some(step) = work.pop() {
        let ordering = match step {
            Step::Lengths(left, right) => left.cmp(&right),
            Step::Nodes(left, left_root, right, right_root) => {
                let left_node = &left[left_root];
                let right_node = &right[right_root];
                let by_kind = kind(left_node).cmp(&kind(right_node));
                if by_kind != Ordering::Equal {
                    by_kind
                } else {
                    match (left_node, right_node) {
                        (KeyNode::Int(left), KeyNode::Int(right)) => left.cmp(right),
                        (KeyNode::Fixed(left), KeyNode::Fixed(right)) => left.compare(*right),
                        (KeyNode::Str(left), KeyNode::Str(right)) => left.cmp(right),
                        (KeyNode::Bytes(left), KeyNode::Bytes(right)) => left.cmp(right),
                        (KeyNode::Bool(left), KeyNode::Bool(right)) => left.cmp(right),
                        (KeyNode::Tuple(left_items), KeyNode::Tuple(right_items))
                        | (KeyNode::List(left_items), KeyNode::List(right_items))
                        | (KeyNode::Deque(left_items), KeyNode::Deque(right_items)) => {
                            sequence(&mut work, left, left_items, right, right_items);
                            Ordering::Equal
                        }
                        (
                            KeyNode::Struct(left_id, left_fields),
                            KeyNode::Struct(right_id, right_fields),
                        ) => left_id.cmp(right_id).then_with(|| {
                            sequence(&mut work, left, left_fields, right, right_fields);
                            Ordering::Equal
                        }),
                        (
                            KeyNode::Enum(left_id, left_variant, left_payload),
                            KeyNode::Enum(right_id, right_variant, right_payload),
                        ) => left_id
                            .cmp(right_id)
                            .then_with(|| left_variant.cmp(right_variant))
                            .then_with(|| {
                                sequence(&mut work, left, left_payload, right, right_payload);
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
                            work.push(Step::Lengths(left_entries.len(), right_entries.len()));
                            for (&(left_key, left_value), &(right_key, right_value)) in
                                left_entries.iter().zip(right_entries).rev()
                            {
                                work.push(Step::Nodes(left, left_value, right, right_value));
                                work.push(Step::Nodes(left, left_key, right, right_key));
                            }
                            Ordering::Equal
                        }
                        (
                            KeyNode::Set {
                                sorted: left_items, ..
                            },
                            KeyNode::Set {
                                sorted: right_items,
                                ..
                            },
                        ) => {
                            sequence(&mut work, left, left_items, right, right_items);
                            Ordering::Equal
                        }
                        _ => unreachable!("equal key kinds have equal shapes"),
                    }
                }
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

#[derive(Clone, Copy)]
pub(crate) struct KeyRef<'a> {
    arena: &'a KeyArena,
    root: usize,
}

pub(crate) enum KeyView<'a> {
    Int(i64),
    Fixed(FixedInt),
    Str(&'a str),
    Bytes(&'a WzBytes),
    Bool(bool),
    Tuple(&'a [usize]),
    List(&'a [usize]),
    Deque(&'a [usize]),
    Struct(u32, &'a [usize]),
    Enum(u32, u32, &'a [usize]),
    Map(&'a [(usize, usize)]),
    Set(&'a [usize]),
}

impl<'a> KeyRef<'a> {
    pub(crate) fn view(self) -> KeyView<'a> {
        match &self.arena.nodes[self.root] {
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

    pub(crate) fn child(self, root: usize) -> KeyRef<'a> {
        KeyRef {
            arena: self.arena,
            root,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;

    use super::*;

    fn hash(key: &MapKey) -> u64 {
        let mut state = DefaultHasher::new();
        key.hash(&mut state);
        state.finish()
    }

    fn chain_leaf() -> Value {
        Value::Enum {
            id: EnumId(77),
            variant: 1,
            payload: Heap::new(Vec::new()),
        }
    }

    #[test]
    fn reconstructed_subkeys_do_not_retain_unrelated_nodes() {
        let mut nested_set = WzSet::default();
        nested_set.insert(MapKey::of(&Value::Int(1)).expect("an Int key"));
        let mut nested_map = WzMap::default();
        let _ = nested_map.insert(
            MapKey::of(&Value::Int(2)).expect("an Int key"),
            Value::Bool(true),
        );
        let ballast = (0..10_000).map(Value::Int).collect();
        let value = Value::Tuple(Heap::new(vec![
            Value::Set(Heap::new(nested_set)),
            Value::Map(Heap::new(nested_map)),
            Value::List(WzList::new(ballast)),
        ]));

        let key = MapKey::of(&value).expect("a hashable tuple");
        assert!(key.arena.nodes.len() > 10_000);
        let Value::Tuple(reconstructed) = key.to_value() else {
            panic!("a tuple key reconstructs as a tuple")
        };
        let Value::Set(set) = &reconstructed[0] else {
            panic!("the first item is a Set")
        };
        let Value::Map(map) = &reconstructed[1] else {
            panic!("the second item is a Map")
        };

        assert_eq!(
            set.iter().next().expect("one Set item").arena.nodes.len(),
            1
        );
        assert_eq!(
            map.iter().next().expect("one Map item").0.arena.nodes.len(),
            1
        );
    }

    #[test]
    fn detached_nested_keys_preserve_laws_and_insertion_order_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                const DEPTH: usize = 10_000;

                let mut deep = chain_leaf();
                for _ in 0..DEPTH {
                    deep = Value::Enum {
                        id: EnumId(77),
                        variant: 0,
                        payload: Heap::new(vec![deep]),
                    };
                }

                let one = MapKey::of(&Value::Int(1)).expect("an Int key");
                let two = MapKey::of(&Value::Int(2)).expect("an Int key");
                let nested_map = |reverse: bool| {
                    let mut map = WzMap::default();
                    if reverse {
                        let _ = map.insert(one.clone(), chain_leaf());
                        let _ = map.insert(two.clone(), deep.clone());
                    } else {
                        let _ = map.insert(two.clone(), deep.clone());
                        let _ = map.insert(one.clone(), chain_leaf());
                    }
                    MapKey::of(&Value::Map(Heap::new(map))).expect("a nested Map key")
                };
                let map_written = nested_map(false);
                let map_reordered = nested_map(true);
                assert_eq!(map_written, map_reordered);
                assert_eq!(map_written.cmp(&map_reordered), Ordering::Equal);
                assert_eq!(hash(&map_written), hash(&map_reordered));

                let empty_map =
                    MapKey::of(&Value::Map(Heap::new(WzMap::default()))).expect("an empty Map key");
                let nested_set = |map: MapKey, reverse: bool| {
                    let mut set = WzSet::default();
                    if reverse {
                        set.insert(empty_map.clone());
                        set.insert(map);
                    } else {
                        set.insert(map);
                        set.insert(empty_map.clone());
                    }
                    MapKey::of(&Value::Set(Heap::new(set))).expect("a nested Set key")
                };
                let set_written = nested_set(map_written.clone(), false);
                let set_reordered = nested_set(map_reordered.clone(), true);
                assert_eq!(set_written, set_reordered);
                assert_eq!(set_written.cmp(&set_reordered), Ordering::Equal);
                assert_eq!(hash(&set_written), hash(&set_reordered));

                let mut singleton = WzSet::default();
                singleton.insert(empty_map.clone());
                let singleton =
                    MapKey::of(&Value::Set(Heap::new(singleton))).expect("a singleton Set key");

                let outer_map = |reverse: bool| {
                    let mut map = WzMap::default();
                    if reverse {
                        let _ = map.insert(singleton.clone(), Value::Int(22));
                        let _ = map.insert(set_reordered.clone(), Value::Int(11));
                    } else {
                        let _ = map.insert(set_written.clone(), Value::Int(11));
                        let _ = map.insert(singleton.clone(), Value::Int(22));
                    }
                    Value::Map(Heap::new(map))
                };
                let written = outer_map(false);
                let reordered = outer_map(true);
                let expected = MapKey::of(&reordered).expect("the reordered outer Map key");
                let written_key = MapKey::of(&written).expect("the written outer Map key");
                assert_eq!(written_key, expected);
                assert_eq!(written_key.cmp(&expected), Ordering::Equal);
                assert_eq!(hash(&written_key), hash(&expected));

                let ballast = (0..10_000).map(Value::Int).collect();
                let envelope =
                    Value::Tuple(Heap::new(vec![written, Value::List(WzList::new(ballast))]));
                let envelope = MapKey::of(&envelope).expect("a tuple around the outer Map");
                let Value::Tuple(reconstructed) = envelope.to_value() else {
                    panic!("the envelope reconstructs as a Tuple")
                };
                let reconstructed_outer = &reconstructed[0];
                let detached = MapKey::of(reconstructed_outer).expect("the detached outer Map");
                assert_eq!(detached, expected);
                assert_eq!(detached.cmp(&expected), Ordering::Equal);
                assert_eq!(hash(&detached), hash(&expected));

                let mut lookup = WzMap::default();
                lookup.insert(detached.clone(), Value::Bool(true));
                assert!(matches!(lookup.get(&expected), Some(Value::Bool(true))));
                let mut membership = WzSet::default();
                assert!(membership.insert(detached));
                assert!(membership.contains(&expected));

                let Value::Map(reconstructed_outer) = reconstructed_outer else {
                    panic!("the first Tuple item is a Map")
                };
                let entries: Vec<_> = reconstructed_outer.iter().collect();
                assert!(matches!(entries[0].1, Value::Int(11)));
                assert!(matches!(entries[1].1, Value::Int(22)));
                let Value::Set(first_set) = entries[0].0.to_value() else {
                    panic!("the first outer key is a Set")
                };
                let elements: Vec<_> = first_set.iter().collect();
                assert_eq!(elements[0], &map_written);
                assert_eq!(elements[1], &empty_map);

                let map_ref = elements[0].root_ref();
                let KeyView::Map(nested_entries) = map_ref.view() else {
                    panic!("the first Set item is a Map")
                };
                assert!(matches!(
                    map_ref.child(nested_entries[0].0).view(),
                    KeyView::Int(2)
                ));
                assert!(matches!(
                    map_ref.child(nested_entries[1].0).view(),
                    KeyView::Int(1)
                ));
                assert!(matches!(
                    elements[1].root_ref().view(),
                    KeyView::Map(empty) if empty.is_empty()
                ));

                drop(deep);
            })
            .expect("a small-stack detachment test thread")
            .join()
            .expect("deep detached keys preserve their laws");
    }
}
