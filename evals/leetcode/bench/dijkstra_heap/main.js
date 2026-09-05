// WZAUDIT: bench dijkstra_heap twin (Node). Same LCG graph, a hand-written binary min-heap of
// [distance, node] pairs (Node has none built in), lazy deletion, same checksum line as main.wzi.
"use strict";

function nextState(state) {
  return (state * 48271) % 2147483647;
}

function less(a, b) {
  return a[0] < b[0] || (a[0] === b[0] && a[1] < b[1]);
}

class MinHeap {
  constructor() {
    this.data = [];
  }
  push(v) {
    const data = this.data;
    data.push(v);
    let i = data.length - 1;
    while (i > 0) {
      const parent = (i - 1) >> 1;
      if (!less(data[i], data[parent])) break;
      const tmp = data[i];
      data[i] = data[parent];
      data[parent] = tmp;
      i = parent;
    }
  }
  pop() {
    const data = this.data;
    if (data.length === 0) return undefined;
    const top = data[0];
    const end = data.pop();
    if (data.length > 0) {
      data[0] = end;
      let i = 0;
      const n = data.length;
      for (;;) {
        const l = 2 * i + 1;
        const r = l + 1;
        let smallest = i;
        if (l < n && less(data[l], data[smallest])) smallest = l;
        if (r < n && less(data[r], data[smallest])) smallest = r;
        if (smallest === i) break;
        const tmp = data[i];
        data[i] = data[smallest];
        data[smallest] = tmp;
        i = smallest;
      }
    }
    return top;
  }
  get length() {
    return this.data.length;
  }
}

function main() {
  const n = 100_000;
  const m = 500_000;
  const modulus = 1_000_000_007;
  const inf = 1_000_000_000_000;
  const adj = [];
  for (let i = 0; i < n; i++) adj.push([]);
  let state = 12345;
  for (let k = 0; k < m; k++) {
    state = nextState(state);
    const u = state % n;
    state = nextState(state);
    const v = state % n;
    state = nextState(state);
    const w = (state % 1000) + 1;
    adj[u].push([v, w]);
    adj[v].push([u, w]);
  }
  const dist = new Array(n).fill(inf);
  const heap = new MinHeap();
  dist[0] = 0;
  heap.push([0, 0]);
  while (heap.length > 0) {
    const [d, u] = heap.pop();
    if (d > dist[u]) continue;
    for (const [v, w] of adj[u]) {
      const nd = d + w;
      if (nd < dist[v]) {
        dist[v] = nd;
        heap.push([nd, v]);
      }
    }
  }
  let reached = 0;
  let checksum = 0;
  for (const d of dist) {
    if (d < inf) {
      reached += 1;
      checksum = (checksum * 31 + d) % modulus;
    }
  }
  console.log(`dijkstra_heap reached=${reached} checksum=${checksum}`);
}

main();
