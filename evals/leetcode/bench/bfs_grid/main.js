// WZAUDIT: bench bfs_grid twin (Node). Same LCG walls, a head-indexed array queue (Node has no
// built-in deque), same neighbor order, same checksum line as main.wzi.
"use strict";

function nextState(state) {
  return (state * 48271) % 2147483647;
}

class Deque {
  constructor() {
    this.items = [];
    this.head = 0;
  }
  pushBack(v) {
    this.items.push(v);
  }
  popFront() {
    if (this.head >= this.items.length) return undefined;
    const v = this.items[this.head];
    this.items[this.head] = undefined;
    this.head += 1;
    if (this.head > 65536 && this.head * 2 > this.items.length) {
      this.items = this.items.slice(this.head);
      this.head = 0;
    }
    return v;
  }
  get length() {
    return this.items.length - this.head;
  }
}

function main() {
  const rows = 1500;
  const cols = 1500;
  const modulus = 1_000_000_007;
  const wall = [];
  for (let r = 0; r < rows; r++) wall.push(new Array(cols).fill(false));
  let state = 12345;
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) {
      state = nextState(state);
      wall[r][c] = state % 100 < 30;
    }
  }
  wall[0][0] = false;
  const dist = [];
  for (let r = 0; r < rows; r++) dist.push(new Array(cols).fill(-1));
  const queue = new Deque();
  dist[0][0] = 0;
  queue.pushBack([0, 0]);
  let reached = 0;
  let checksum = 0;
  while (queue.length > 0) {
    const [r, c] = queue.popFront();
    const d = dist[r][c];
    reached += 1;
    checksum = (checksum * 31 + d) % modulus;
    if (r > 0 && !wall[r - 1][c] && dist[r - 1][c] === -1) {
      dist[r - 1][c] = d + 1;
      queue.pushBack([r - 1, c]);
    }
    if (r + 1 < rows && !wall[r + 1][c] && dist[r + 1][c] === -1) {
      dist[r + 1][c] = d + 1;
      queue.pushBack([r + 1, c]);
    }
    if (c > 0 && !wall[r][c - 1] && dist[r][c - 1] === -1) {
      dist[r][c - 1] = d + 1;
      queue.pushBack([r, c - 1]);
    }
    if (c + 1 < cols && !wall[r][c + 1] && dist[r][c + 1] === -1) {
      dist[r][c + 1] = d + 1;
      queue.pushBack([r, c + 1]);
    }
  }
  console.log(`bfs_grid reached=${reached} checksum=${checksum}`);
}

main();
