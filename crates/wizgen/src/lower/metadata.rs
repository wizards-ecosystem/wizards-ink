use wizexec::compiled::abi::Close;
use wizexec::compiled::layouts::{Kind, Layout, Payload, Table};
use wizir::ids::Close as Target;
use wizir::run_world::RunWorld;

use super::layouts::{Form, Layouts};

#[derive(Debug, Default)]
pub struct Metadata {
    layouts: Vec<Layout>,
    pub(super) closers: Vec<(u32, Target)>,
    payloads: Vec<Payload>,
    offsets: Vec<u32>,
}

impl Metadata {
    pub fn new(
        layouts: &Layouts,
        world: &RunWorld,
        mut resolve: impl FnMut(Target) -> Result<Close, String>,
    ) -> Result<Self, String> {
        let mut data = Self::unlinked(layouts, world)?;
        for &(index, target) in &data.closers {
            data.layouts[index as usize].close = Some(resolve(target)?);
        }
        Ok(data)
    }

    pub(super) fn unlinked(layouts: &Layouts, world: &RunWorld) -> Result<Self, String> {
        let mut data = Self::default();
        for entry in layouts.entries() {
            let first = index(data.payloads.len())?;
            let kind = match entry.form {
                Form::Scalar(_) => Kind::Scalar,
                Form::Text => {
                    data.payload(entry.object_size, &[])?;
                    Kind::Text
                }
                Form::Sequence { element } => {
                    let (stride, _, counted) = layouts.value(element)?;
                    data.payload(stride, if counted { &[0] } else { &[] })?;
                    Kind::Buffer
                }
                Form::Tuple | Form::Struct { .. } => {
                    if let Form::Struct { declaration } = entry.form
                        && let Some(close) = world.structs[declaration.0 as usize].close
                    {
                        data.closers.push((index(data.layouts.len())?, close));
                    }
                    data.payload(entry.object_size, &entry.counted)?;
                    Kind::Block
                }
                Form::Enum { .. } => {
                    for variant in &entry.variants {
                        data.payload(variant.size, &variant.counted)?;
                    }
                    Kind::Block
                }
            };
            data.layouts.push(Layout {
                kind,
                first,
                variants: index(data.payloads.len())? - first,
                close: None,
            });
        }
        Ok(data)
    }

    fn payload(&mut self, bytes: u32, offsets: &[u32]) -> Result<(), String> {
        let first = index(self.offsets.len())?;
        self.offsets.extend_from_slice(offsets);
        self.payloads.push(Payload {
            bytes,
            first,
            pointers: index(self.offsets.len())? - first,
        });
        Ok(())
    }

    pub fn table(&self) -> Table<'_> {
        Table {
            layouts: &self.layouts,
            payloads: &self.payloads,
            offsets: &self.offsets,
        }
    }
}

fn index(value: usize) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| "native layout table exceeds u32".to_owned())
}
