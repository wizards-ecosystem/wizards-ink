trait Trip {
    fn emission(&self) -> f64;
    fn label(&self) -> String;
}

struct Car {
    km: f64,
}

struct Train {
    km: f64,
}

impl Trip for Car {
    fn emission(&self) -> f64 {
        0.17 * self.km
    }

    fn label(&self) -> String {
        format!("car {} km", self.km)
    }
}

impl Trip for Train {
    fn emission(&self) -> f64 {
        0.04 * self.km + 0.5
    }

    fn label(&self) -> String {
        format!("train {} km", self.km)
    }
}

fn total<T: Trip>(trips: &[T]) -> f64 {
    trips.iter().map(Trip::emission).sum()
}

fn highest<T: Trip>(trips: &[T]) -> Option<String> {
    trips
        .iter()
        .max_by(|a, b| a.emission().total_cmp(&b.emission()))
        .map(Trip::label)
}

fn main() {
    let cars = [Car { km: 12.5 }, Car { km: 30.5 }];
    let trains = [Train { km: 120.5 }, Train { km: 80.5 }];
    println!(
        "cars: {:.2} kg, highest {}",
        total(&cars),
        highest(&cars).unwrap_or_default()
    );
    println!(
        "trains: {:.2} kg, highest {}",
        total(&trains),
        highest(&trains).unwrap_or_default()
    );
}
