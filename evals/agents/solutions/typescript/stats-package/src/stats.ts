export function mean(xs: readonly number[]): number {
  if (xs.length === 0) throw new RangeError("the mean of an empty sample");
  return xs.reduce((total, x) => total + x, 0) / xs.length;
}

export function median(xs: readonly number[]): number {
  if (xs.length === 0) throw new RangeError("the median of an empty sample");
  const sorted = xs.toSorted((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[middle]! : mean(sorted.slice(middle - 1, middle + 1));
}
