trait Shape {
    fn area(&self) -> f64;
    fn label(&self) -> String;
}

struct Circle {
    radius: f64,
}

struct Square {
    side: f64,
}

impl Shape for Circle {
    fn area(&self) -> f64 {
        #[allow(clippy::approx_constant)]
        let pi = 3.14159;
        pi * self.radius * self.radius
    }

    fn label(&self) -> String {
        format!("circle r={:.1}", self.radius)
    }
}

impl Shape for Square {
    fn area(&self) -> f64 {
        self.side * self.side
    }

    fn label(&self) -> String {
        format!("square s={:.1}", self.side)
    }
}

fn total_area<T: Shape>(shapes: &[T]) -> f64 {
    shapes.iter().map(Shape::area).sum()
}

fn biggest<T: Shape>(shapes: &[T]) -> Option<String> {
    shapes
        .iter()
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .map(Shape::label)
}

fn main() {
    let circles = [Circle { radius: 1.0 }, Circle { radius: 2.0 }];
    let squares = [Square { side: 3.0 }, Square { side: 1.5 }];
    println!(
        "circles: {:.2}, biggest {}",
        total_area(&circles),
        biggest(&circles).unwrap_or_default()
    );
    println!(
        "squares: {:.2}, biggest {}",
        total_area(&squares),
        biggest(&squares).unwrap_or_default()
    );
}
