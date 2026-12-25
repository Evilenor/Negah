"""Collects the licence texts of every crate linked into the Windows build.

    python tools/licenses.py <output file>
"""
import json, subprocess, sys
from pathlib import Path

meta = json.loads(subprocess.check_output(
    ['cargo', 'metadata', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc']))
packages = {p['id']: p for p in meta['packages']}
nodes = {n['id']: n for n in meta['resolve']['nodes']}

# Normal dependencies only: build and test helpers are not shipped.
seen, todo = set(), list(meta['workspace_members'])
while todo:
    node = todo.pop()
    if node in seen:
        continue
    seen.add(node)
    todo += [d['pkg'] for d in nodes[node]['deps'] if any(k['kind'] is None for k in d['dep_kinds'])]

parts = ['Third-party software in Negah\n']
for pkg in sorted((packages[i] for i in seen if i not in meta['workspace_members']), key=lambda p: p['name']):
    folder = Path(pkg['manifest_path']).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(('LICENSE', 'LICENCE', 'COPYING', 'NOTICE', 'UNLICENSE')))
    parts.append(f"\n{'=' * 72}\n{pkg['name']} {pkg['version']}  ({pkg['license']})\n{pkg.get('repository') or ''}\n")
    for f in files:
        parts.append(f"\n--- {f.name} ---\n{f.read_text(encoding='utf-8', errors='replace')}\n")
    if not files:
        parts.append(f"Authors: {', '.join(pkg['authors'])}. Licence text: https://spdx.org/licenses/\n")
Path(sys.argv[1]).write_text(''.join(parts), encoding='utf-8')
print(f'{len(seen) - len(meta["workspace_members"])} crates listed')
