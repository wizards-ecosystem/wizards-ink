use crate::check::types::materialize::{Materializer, Producer};

#[derive(Default, Debug)]
pub(super) struct Formula {
    pub(super) always: bool,
    pub(super) params: Vec<u32>,
    capacity: u64,
}

impl Formula {
    pub(super) fn new<M: Producer>(always: bool, meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        let formula = Self {
            always,
            ..Self::default()
        };
        meter.poll()?;
        Ok(formula)
    }

    pub(super) fn param<M: Producer>(index: u32, meter: &M) -> Result<Self, M::Error> {
        let mut formula = Self::new(false, meter)?;
        formula.insert(index, meter)?;
        Ok(formula)
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "the union retires `other`, whose drop it prepays"
    )]
    pub(super) fn union<M: Producer>(&mut self, other: Self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        let mut left = 0;
        let mut additional = 0;
        let mut shift_work = 0;
        let mut commit_work = 0;
        for index in &other.params {
            meter.work(1)?;
            commit_work = meter.add(commit_work, 1)?;
            let present = loop {
                if left == self.params.len() {
                    break false;
                }
                meter.work(2)?;
                commit_work = meter.add(commit_work, 2)?;
                match self.params[left].cmp(index) {
                    std::cmp::Ordering::Less => left += 1,
                    std::cmp::Ordering::Equal => {
                        left += 1;
                        break true;
                    }
                    std::cmp::Ordering::Greater => break false,
                }
            };
            if present {
                continue;
            }
            meter.work(1)?;
            meter.nodes(1)?;
            additional = meter.add(additional, 1)?;
            shift_work = meter.add(shift_work, self.params.len() - left)?;
        }
        meter.grow(&mut self.params, &mut self.capacity, additional)?;
        for _ in 0..additional {
            meter.prepay_retirement(1)?;
        }
        meter.work(shift_work)?;
        meter.work(commit_work)?;
        other.prepare_drop(meter)?;
        meter.poll()?;
        let mut position = 0;
        for &index in &other.params {
            let present = loop {
                if position == self.params.len() {
                    break false;
                }
                match self.params[position].cmp(&index) {
                    std::cmp::Ordering::Less => position += 1,
                    std::cmp::Ordering::Equal => {
                        position += 1;
                        break true;
                    }
                    std::cmp::Ordering::Greater => break false,
                }
            };
            if !present {
                self.params.insert(position, index);
                position += 1;
            }
        }
        self.always |= other.always;
        Ok(())
    }

    pub(super) fn equal<M: Materializer>(&self, other: &Self, meter: &M) -> Result<bool, M::Error> {
        meter.work(2)?;
        if self.always != other.always {
            meter.poll()?;
            return Ok(false);
        }
        meter.work(2)?;
        if self.params.len() != other.params.len() {
            meter.poll()?;
            return Ok(false);
        }
        for (left, right) in self.params.iter().zip(&other.params) {
            meter.work(2)?;
            if left != right {
                meter.poll()?;
                return Ok(false);
            }
        }
        meter.poll()?;
        Ok(true)
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        meter.work(self.params.len())?;
        meter.poll()
    }

    pub(super) fn into_params<M: Materializer>(self, meter: &M) -> Result<Vec<u32>, M::Error> {
        meter.work(1)?;
        meter.poll()?;
        Ok(self.params)
    }

    pub(super) fn insert<M: Producer>(&mut self, index: u32, meter: &M) -> Result<(), M::Error> {
        let mut low = 0;
        let mut high = self.params.len();
        while low < high {
            meter.work(2)?;
            let middle = low + (high - low) / 2;
            match self.params[middle].cmp(&index) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Equal => {
                    meter.poll()?;
                    return Ok(());
                }
                std::cmp::Ordering::Greater => high = middle,
            }
        }
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.params, &mut self.capacity, 1)?;
        meter.prepay_retirement(1)?;
        meter.work(self.params.len() - low)?;
        meter.poll()?;
        self.params.insert(low, index);
        Ok(())
    }
}
