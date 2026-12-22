interface Shape {
  area(): number;
  label(): string;
}

class Circle implements Shape {
  readonly radius: number;

  constructor(radius: number) {
    this.radius = radius;
  }

  area(): number {
    return 3.14159 * this.radius ** 2;
  }

  label(): string {
    return `circle r=${this.radius.toFixed(1)}`;
  }
}

class Square implements Shape {
  readonly side: number;

  constructor(side: number) {
    this.side = side;
  }

  area(): number {
    return this.side ** 2;
  }

  label(): string {
    return `square s=${this.side.toFixed(1)}`;
  }
}

function totalArea<T extends Shape>(shapes: T[]): number {
  return shapes.reduce((total, shape) => total + shape.area(), 0);
}

function biggest<T extends Shape>(shapes: T[]): string {
  return shapes.reduce((best, shape) => (shape.area() > best.area() ? shape : best)).label();
}

const circles = [new Circle(1), new Circle(2)];
const squares = [new Square(3), new Square(1.5)];
console.log(`circles: ${totalArea(circles).toFixed(2)}, biggest ${biggest(circles)}`);
console.log(`squares: ${totalArea(squares).toFixed(2)}, biggest ${biggest(squares)}`);
