interface Trip {
  emission(): number;
  label(): string;
}

class Car implements Trip {
  readonly km: number;

  constructor(km: number) {
    this.km = km;
  }

  emission(): number {
    return 0.17 * this.km;
  }

  label(): string {
    return `car ${this.km} km`;
  }
}

class Train implements Trip {
  readonly km: number;

  constructor(km: number) {
    this.km = km;
  }

  emission(): number {
    return 0.04 * this.km + 0.5;
  }

  label(): string {
    return `train ${this.km} km`;
  }
}

function total<T extends Trip>(trips: T[]): number {
  return trips.reduce((kg, trip) => kg + trip.emission(), 0);
}

function highest<T extends Trip>(trips: T[]): string {
  return trips.reduce((top, trip) => (trip.emission() > top.emission() ? trip : top)).label();
}

const cars = [new Car(12.5), new Car(30.5)];
const trains = [new Train(120.5), new Train(80.5)];
console.log(`cars: ${total(cars).toFixed(2)} kg, highest ${highest(cars)}`);
console.log(`trains: ${total(trains).toFixed(2)} kg, highest ${highest(trains)}`);
