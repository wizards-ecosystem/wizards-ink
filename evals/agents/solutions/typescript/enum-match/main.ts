type Report =
  | { kind: "clear" }
  | { kind: "rain"; millimetres: number }
  | { kind: "snow"; centimetres: number };

function advice(report: Report): string {
  switch (report.kind) {
    case "clear":
      return "sunglasses";
    case "rain":
      return report.millimetres < 10 ? "umbrella" : "raincoat";
    case "snow":
      return `boots, ${report.centimetres} cm`;
    default:
      return report satisfies never;
  }
}

const reports: Report[] = [
  { kind: "clear" },
  { kind: "rain", millimetres: 4 },
  { kind: "rain", millimetres: 25 },
  { kind: "snow", centimetres: 12 },
];
for (const report of reports) {
  console.log(advice(report));
}
