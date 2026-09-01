export function sitePath(value: string): string {
  const base = import.meta.env.BASE_URL;
  const relative = value.replace(/^\/+/, "");
  return `${base}${relative}`.replace(/\/+/g, "/");
}
