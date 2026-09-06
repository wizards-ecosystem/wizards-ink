use crate::check::types::materialize::Materializer;

#[derive(Debug, Default)]
pub(super) struct Formula {
    pub(super) always: bool,
    pub(super) params: Vec<u32>,
    capacity: u64,
}

impl Formula {
    pub(super) fn new<M: Materializer>(always: bool, meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        Ok(Self {
            always,
            ..Self::default()
        })
    }

    pub(super) fn param<M: Materializer>(index: u32, meter: &M) -> Result<Self, M::Error> {
        let mut formula = Self::new(false, meter)?;
        formula.insert(index, meter)?;
        Ok(formula)
    }

    fn insert<M: Materializer>(&mut self, index: u32, meter: &M) -> Result<(), M::Error> {
        let mut low = 0;
        let mut high = self.params.len();
        while low < high {
            meter.work(2)?;
            let middle = low + (high - low) / 2;
            match self.params[middle].cmp(&index) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Equal => return Ok(()),
                std::cmp::Ordering::Greater => high = middle,
            }
        }
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.params, &mut self.capacity, 1)?;
        meter.work(self.params.len() - low)?;
        meter.poll()?;
        self.params.insert(low, index);
        Ok(())
    }

    pub(super) fn union<M: Materializer>(
        &mut self,
        other: Self,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        for index in &other.params {
            meter.work(1)?;
            self.insert(*index, meter)?;
        }
        other.prepare_drop(meter)?;
        meter.poll()?;
        self.always |= other.always;
        Ok(())
    }

    pub(super) fn equal<M: Materializer>(&self, other: &Self, meter: &M) -> Result<bool, M::Error> {
        meter.work(2)?;
        if self.always != other.always {
            return Ok(false);
        }
        meter.work(2)?;
        if self.params.len() != other.params.len() {
            return Ok(false);
        }
        for (left, right) in self.params.iter().zip(&other.params) {
            meter.work(2)?;
            if left != right {
                return Ok(false);
            }
        }
        meter.poll()?;
        Ok(true)
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        meter.work(self.params.len())
    }
}
