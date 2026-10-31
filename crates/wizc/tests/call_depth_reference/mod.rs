mod model;
mod scenarios;

pub(crate) use model::{Cause, Event, Failure, Kind, Observation, Origin, Role, simulate};
pub(crate) use scenarios::{Adapter, Variant, scenarios};
