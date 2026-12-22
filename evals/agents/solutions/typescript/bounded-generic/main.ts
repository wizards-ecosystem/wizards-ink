interface Priced {
  readonly cents: number;
}

class Book implements Priced {
  readonly title: string;
  readonly cents: number;

  constructor(title: string, cents: number) {
    this.title = title;
    this.cents = cents;
  }
}

const COFFEE_CENTS = { small: 250, large: 400 };

class Coffee implements Priced {
  readonly size: keyof typeof COFFEE_CENTS;

  constructor(size: keyof typeof COFFEE_CENTS) {
    this.size = size;
  }

  get cents(): number {
    return COFFEE_CENTS[this.size];
  }
}

class Cart<T extends Priced> {
  readonly items: T[] = [];

  add(item: T): void {
    this.items.push(item);
  }
}

function total<T extends Priced>(cart: Cart<T>): number {
  return cart.items.reduce((sum, item) => sum + item.cents, 0);
}

const books = new Cart<Book>();
books.add(new Book("Dune", 1200));
books.add(new Book("Emma", 800));
const coffees = new Cart<Coffee>();
coffees.add(new Coffee("small"));
coffees.add(new Coffee("large"));
coffees.add(new Coffee("large"));
console.log(`books: ${books.items.length} items, ${total(books)} cents`);
console.log(`coffees: ${coffees.items.length} items, ${total(coffees)} cents`);
