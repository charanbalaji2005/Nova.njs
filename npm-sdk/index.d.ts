export const compilerPath: string;
export interface Options { cwd?: string }
export interface Output { stdout: string; stderr: string }
export interface Build extends Output { wasm: string; js: string; types: string; html?: string }
export function check(file: string, options?: Options): Promise<Output>;
export function run(file: string, options?: Options & { args?: string[] }): Promise<Output>;
export function compile(file: string, options?: Options & {
  outDir?: string;
  target?: 'wasm32' | 'web';
}): Promise<Build>;
