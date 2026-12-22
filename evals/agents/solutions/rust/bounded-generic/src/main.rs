trait Priced {
    fn cents(&self) -> u32;
}

struct Book {
    title: String,
    price: u32,
}

impl Priced for Book {
    fn cents(&self) -> u32 {
        self.price
    }
}

enum Coffee {
    Small,
    Large,
}

impl Priced for Coffee {
    fn cents(&self) -> u32 {
        match self {
            Coffee::Small => 250,
            Coffee::Large => 400,
        }
    }
}

struct Cart<T> {
    items: Vec<T>,
}

impl<T> Cart<T> {
    fn new() -> Self {
        Cart { items: Vec::new() }
    }

    fn add(&mut self, item: T) {
        self.items.push(item);
    }
}

fn total<T: Priced>(cart: &Cart<T>) -> u32 {
    cart.items.iter().map(Priced::cents).sum()
}

fn main() {
    let mut books = Cart::new();
    books.add(Book {
        title: "Dune".into(),
        price: 1200,
    });
    books.add(Book {
        title: "Emma".into(),
        price: 800,
    });
    let mut coffees = Cart::new();
    coffees.add(Coffee::Small);
    coffees.add(Coffee::Large);
    coffees.add(Coffee::Large);
    println!(
        "books: {} items, {} cents",
        books.items.len(),
        total(&books)
    );
    println!(
        "coffees: {} items, {} cents",
        coffees.items.len(),
        total(&coffees)
    );
}
