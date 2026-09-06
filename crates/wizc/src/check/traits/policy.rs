use crate::check::types::Ty;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary};

pub(super) trait Policy: Materializer {
    fn copy_ty(&self, ty: &Ty) -> Result<Ty, Self::Error>;
    fn instantiate_ty(&self, ty: &Ty, args: &[Ty]) -> Result<Ty, Self::Error>;
    fn retire_ty(&self, ty: &Ty) -> Result<(), Self::Error>;
}

impl Policy for Controlled<'_> {
    fn copy_ty(&self, ty: &Ty) -> Result<Ty, Self::Error> {
        ty.copy_in(self.0)
    }

    fn instantiate_ty(&self, ty: &Ty, args: &[Ty]) -> Result<Ty, Self::Error> {
        ty.instantiate_in(args, self.0)
    }

    fn retire_ty(&self, ty: &Ty) -> Result<(), Self::Error> {
        let work = ty.retirement_work_in(self.0)?;
        self.0.work(work)
    }
}

impl Policy for Ordinary {
    fn copy_ty(&self, ty: &Ty) -> Result<Ty, Self::Error> {
        Ok(ty.clone())
    }

    fn instantiate_ty(&self, ty: &Ty, args: &[Ty]) -> Result<Ty, Self::Error> {
        Ok(ty.instantiate(args))
    }

    fn retire_ty(&self, _: &Ty) -> Result<(), Self::Error> {
        Ok(())
    }
}
