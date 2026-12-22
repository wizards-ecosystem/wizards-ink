class Short extends Error {}

class Transaction implements Disposable {
  readonly name: string;
  balance: number;
  complete = false;

  constructor(name: string, balance: number) {
    this.name = name;
    this.balance = balance;
    console.log(`begin ${name}`);
  }

  apply(amount: number): void {
    if (this.balance + amount < 0) throw new Short(`short by ${-(this.balance + amount)}`);
    this.balance += amount;
  }

  [Symbol.dispose](): void {
    console.log(this.complete ? `commit ${this.name} at ${this.balance}` : `rollback ${this.name}`);
  }
}

function transfer(name: string, balance: number, amounts: number[]): number {
  using transaction = new Transaction(name, balance);
  for (const amount of amounts) transaction.apply(amount);
  transaction.complete = true;
  return transaction.balance;
}

let balance = 100;
for (const [name, amounts] of [["rent", [-30, 20]], ["trip", [-60, -50, 40]]] as const) {
  try {
    balance = transfer(name, balance, [...amounts]);
    console.log(`${name} left ${balance}`);
  } catch (error) {
    if (!(error instanceof Short)) throw error;
    console.log(`${name} failed: ${error.message}`);
  }
}
console.log(`balance ${balance}`);
