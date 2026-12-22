class ConnectionError extends Error {}

class Connection implements Disposable {
  readonly name: string;
  readonly #sent: string[] = [];

  constructor(name: string) {
    if (name === "") throw new ConnectionError("no name");
    this.name = name;
    console.log(`opened ${name}`);
  }

  get count(): number {
    return this.#sent.length;
  }

  send(message: string): void {
    if (message === "") throw new ConnectionError(`empty message on ${this.name}`);
    this.#sent.push(message);
  }

  [Symbol.dispose](): void {
    console.log(`closed ${this.name} after ${this.count} messages`);
  }
}

function session(name: string, messages: string[]): number {
  using connection = new Connection(name);
  for (const message of messages) connection.send(message);
  return connection.count;
}

function report(name: string, messages: string[]): void {
  try {
    console.log(`${name} sent ${session(name, messages)}`);
  } catch (error) {
    if (!(error instanceof ConnectionError)) throw error;
    console.log(`${name} failed: ${error.message}`);
  }
}

report("good", ["hi", "there"]);
report("bad", ["hi", "", "never"]);
