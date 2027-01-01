// Builds the casting program for Windows from the source of isaacs-simple-screencast, where the app expects it.
// Usage: pnpm build:cast <folder of isaacs-simple-screencast>
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const source = join(resolve(process.argv[2] ?? ''), 'pc');
if (!process.argv[2] || !existsSync(join(source, 'sidecar.go'))) {
    console.error('Usage: pnpm build:cast <folder of isaacs-simple-screencast>');
    process.exit(1);
}

const output = join(
    dirname(fileURLToPath(import.meta.url)),
    '../src-tauri/binaries/isaacs-simple-screencast-x86_64-pc-windows-msvc.exe'
);
execFileSync(
    'go',
    ['build', '-trimpath', '-ldflags', '-H=windowsgui -s -w', '-o', output, '.'],
    { cwd: source, stdio: 'inherit' }
);
console.log(`Built ${output}`);
