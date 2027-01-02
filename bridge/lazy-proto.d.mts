import type { Plugin } from 'esbuild';

export interface LazyTypes {
  source: string;
  count: number;
}

export function lazyTypes(source: string): LazyTypes | undefined;
export function lazyProto(): Plugin;
