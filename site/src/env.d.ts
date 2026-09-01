/// <reference types="astro/client" />

declare module "*.wzi?raw" {
  const source: string;
  export default source;
}
