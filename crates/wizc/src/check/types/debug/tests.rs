use std::fmt::{self, Write};

use crate::check::types::{EnumId, StructId, Ty};
use crate::numeric::{FloatKind, IntKind};

#[derive(Debug)]
#[expect(
    dead_code,
    reason = "derived Debug is the reference implementation under test"
)]
enum Derived {
    Int,
    Float,
    Fixed(IntKind),
    Raw(FloatKind),
    Bool,
    Str,
    Bytes,
    Never,
    Error,
    Tuple(Vec<Derived>),
    List(Box<Derived>),
    Map(Box<Derived>, Box<Derived>),
    Set(Box<Derived>),
    Deque(Box<Derived>),
    Heap(Box<Derived>),
    Fn(Vec<Derived>, Box<Derived>),
    Task(Box<Derived>),
    Chan(Box<Derived>),
    Struct(StructId, Vec<Derived>),
    Enum(EnumId, Vec<Derived>),
    Param(u32),
    Var(u32),
}

impl From<&Ty> for Derived {
    fn from(ty: &Ty) -> Self {
        match ty {
            Ty::Int => Self::Int,
            Ty::Float => Self::Float,
            Ty::Fixed(kind) => Self::Fixed(*kind),
            Ty::Raw(kind) => Self::Raw(*kind),
            Ty::Bool => Self::Bool,
            Ty::Str => Self::Str,
            Ty::Bytes => Self::Bytes,
            Ty::Never => Self::Never,
            Ty::Error => Self::Error,
            Ty::Tuple(items) => Self::Tuple(items.iter().map(Self::from).collect()),
            Ty::List(inner) => Self::List(Box::new(Self::from(inner.as_ref()))),
            Ty::Map(key, value) => Self::Map(
                Box::new(Self::from(key.as_ref())),
                Box::new(Self::from(value.as_ref())),
            ),
            Ty::Set(inner) => Self::Set(Box::new(Self::from(inner.as_ref()))),
            Ty::Deque(inner) => Self::Deque(Box::new(Self::from(inner.as_ref()))),
            Ty::Heap(inner) => Self::Heap(Box::new(Self::from(inner.as_ref()))),
            Ty::Fn(args, result, _) => Self::Fn(
                args.iter().map(Self::from).collect(),
                Box::new(Self::from(result.as_ref())),
            ),
            Ty::Task(inner) => Self::Task(Box::new(Self::from(inner.as_ref()))),
            Ty::Chan(inner) => Self::Chan(Box::new(Self::from(inner.as_ref()))),
            Ty::Struct(id, args) => Self::Struct(*id, args.iter().map(Self::from).collect()),
            Ty::Enum(id, args) => Self::Enum(*id, args.iter().map(Self::from).collect()),
            Ty::Param(number) => Self::Param(*number),
            Ty::Var(number) => Self::Var(*number),
        }
    }
}

#[test]
fn every_variant_preserves_derived_debug_in_all_formatting_modes() {
    let ty = Ty::Tuple(vec![
        Ty::Int,
        Ty::Float,
        Ty::Bool,
        Ty::Str,
        Ty::Bytes,
        Ty::Never,
        Ty::Error,
        Ty::unit(),
        Ty::Tuple(vec![Ty::Bool]),
        Ty::List(Box::new(Ty::Str)),
        Ty::Map(Box::new(Ty::Int), Box::new(Ty::List(Box::new(Ty::Float)))),
        Ty::Set(Box::new(Ty::Str)),
        Ty::Deque(Box::new(Ty::Float)),
        Ty::Heap(Box::new(Ty::Int)),
        Ty::Fn(
            vec![],
            Box::new(Ty::unit()),
            crate::check::types::Row::free(),
        ),
        Ty::Fn(
            vec![Ty::Str, Ty::Int],
            Box::new(Ty::Bool),
            crate::check::types::Row::free(),
        ),
        Ty::Task(Box::new(Ty::Bool)),
        Ty::Chan(Box::new(Ty::Str)),
        Ty::Struct(StructId(31), vec![]),
        Ty::Struct(
            StructId(32),
            vec![Ty::Int, Ty::List(Box::new(Ty::Param(42)))],
        ),
        Ty::Enum(EnumId(127), vec![]),
        Ty::Enum(EnumId(128), vec![Ty::Str]),
        Ty::Param(255),
        Ty::Var(256),
    ]);
    let derived = Derived::from(&ty);
    macro_rules! parity {
        ($($format:literal),+ $(,)?) => {
            $(assert_eq!(format!($format, ty), format!($format, derived), "format {}", $format);)+
        };
    }
    parity!(
        "{:?}",
        "{:#?}",
        "{:x?}",
        "{:#x?}",
        "{:X?}",
        "{:#X?}",
        "{:08?}",
        "{:+#08x?}",
        "{:>12?}",
        "{:.<15?}",
        "{:.3?}",
        "{:#>12.3?}",
    );
    assert_eq!(
        format!("{:#?}", [Some(&ty)]),
        format!("{:#?}", [Some(&derived)])
    );
}

struct Count(usize);

impl Write for Count {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0 += text.len();
        Ok(())
    }
}

#[test]
fn nested_debug_uses_the_default_thread_stack() {
    std::thread::spawn(|| {
        let mut ty = Ty::Int;
        for _ in 0..8_192 {
            ty = Ty::List(Box::new(ty));
        }
        let mut normal = Count(0);
        write!(normal, "{ty:?}").unwrap();
        assert_eq!(normal.0, 6 * 8_192 + 3);
        drop(ty);

        let mut ty = Ty::Bool;
        for _ in 0..2_048 {
            ty = Ty::List(Box::new(ty));
        }
        let mut pretty = Count(0);
        write!(pretty, "{ty:#?}").unwrap();
        assert_eq!(pretty.0, 4 * 2_048 * 2_048 + 9 * 2_048 + 4);
        drop(ty);
    })
    .join()
    .expect("type debug rendering uses the ordinary thread stack");
}
