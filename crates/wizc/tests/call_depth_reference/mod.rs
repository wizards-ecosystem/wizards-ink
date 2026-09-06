mod model;
mod scenarios;

pub use model::{Cause, Event, Failure, Kind, Observation, Origin, Role, simulate};
pub use scenarios::{Adapter, Variant, scenarios};
